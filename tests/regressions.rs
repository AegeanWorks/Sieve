//! Regression cases found by differential review against Python's `re`.
//!
//! Each case here once produced a wrong span. Keep them: they pin the
//! leftmost-first behaviour of the Pike VM's branch-path priority.

use sieve::ast::Flags;
use sieve::Regex;

type SpanCase<'a> = (&'a str, &'a str, &'a [(usize, usize)]);

fn found(pattern: &str, text: &str) -> Option<String> {
    Regex::new(pattern)
        .unwrap_or_else(|e| panic!("pattern {pattern:?} failed to compile: {e}"))
        .find(text)
        .map(|m| m.as_str(text).to_string())
}

#[test]
fn counted_repeat_keeps_leftmost_match() {
    // A later `112` used to override the earlier `31` because its thread had
    // priority 0 at end of input.
    assert_eq!(found(r"\d{1,3}", "b31bc1c 112 "), Some("31".into()));
}

#[test]
fn alternation_prefers_its_first_branch() {
    // An optional first branch used to lose to `.+` in the second branch.
    assert_eq!(found(r"b?1?|.+", "ba1 b"), Some("b".into()));
    assert_eq!(found(r"a|ab", "ab"), Some("a".into()));
    assert_eq!(found(r"ab|a", "ab"), Some("ab".into()));
}

#[test]
fn greedy_repeats_extend_before_exiting() {
    assert_eq!(found("a+", "xxaaay"), Some("aaa".into()));
    assert_eq!(found("a*", "aab"), Some("aa".into()));
    assert_eq!(found(".+", "aba1"), Some("aba1".into()));
    assert_eq!(found(r"c*", "c"), Some("c".into()));
    assert_eq!(found(r"\w*", "1_2abc3c"), Some("1_2abc3c".into()));
    assert_eq!(found(r"[^ab]*.*?", "2 _b_c"), Some("2 _".into()));
}

#[test]
fn lazy_repeats_take_the_shortest_path() {
    assert_eq!(found("a+?", "aa"), Some("a".into()));
    assert_eq!(found("a.*?b", "a1b2b"), Some("a1b".into()));
    assert_eq!(found(r"1{1,3}?|[a-c]*", "a1b2a3c_c_2a"), Some("a".into()));
}

#[test]
fn nested_quantifiers_and_groups() {
    assert_eq!(
        found(r"(?:b+?a+a+|c+){0,2}.{1,3}?\d*", "1 "),
        Some("1".into())
    );
    assert_eq!(found(r"\d?[abc]{1,3}", "3aa_222aa"), Some("3aa".into()));
    assert_eq!(
        found(
            r"\w{1,3}(?:[^ab]*?)*?([^ab]{1,3}[a-c]??[^ab]{1,3}?){1,3}",
            "a1_ 3212"
        ),
        Some("a1_ 321".into())
    );
}

#[test]
fn word_boundaries_use_ascii_word_characters() {
    // `\w` is documented as [A-Za-z0-9_], so 'é' must count as a non-word
    // character for `\b`/`\B` too. The boundary before 'é' here is a
    // non-boundary, so `\B` matches.
    assert_eq!(found(r"\w+\W\B", "a éa"), Some("a ".into()));
    assert_eq!(found(r"\bé\b", "x é y"), None);
}

#[test]
fn absolute_anchors_ignore_multiline() {
    let multiline = Flags {
        multi_line: true,
        ..Flags::default()
    };
    let text = "abc\ndef\n";

    let start = Regex::with_flags(r"\Aabc", multiline).unwrap();
    assert_eq!(start.find(text).map(|m| m.as_str(text)), Some("abc"));

    // `^abc` would match at a line start, but \A only at the buffer start.
    let start = Regex::with_flags(r"\Adef", multiline).unwrap();
    assert!(start.find(text).is_none());

    let end = Regex::with_flags(r"def\z", multiline).unwrap();
    assert!(end.find(text).is_none()); // trailing newline is not the absolute end
    assert_eq!(
        end.find("abc\ndef").map(|m| m.as_str("abc\ndef")),
        Some("def")
    );

    let end_line = Regex::with_flags(r"(?m)^def$", Flags::default()).unwrap();
    assert_eq!(end_line.find(text).map(|m| m.as_str(text)), Some("def"));

    let both = Regex::with_flags(r"\Aabc\z", multiline).unwrap();
    assert!(both.find(text).is_none());
    assert!(both.find("abc").is_some());
}

#[test]
fn empty_match_then_longer_at_same_position() {
    // Python's finditer retries the same position for a non-empty match after
    // an empty one; a plain "advance one char" loop drops the longer match.
    let re = Regex::new(r"b*?\w*?").unwrap();
    let text = "c 3c";
    let found: Vec<(usize, usize, &str)> = re
        .find_iter(text)
        .map(|m| (m.start, m.end, m.as_str(text)))
        .collect();
    assert_eq!(
        found,
        vec![
            (0, 0, ""),
            (0, 1, "c"),
            (1, 1, ""),
            (2, 2, ""),
            (2, 3, "3"),
            (3, 3, ""),
            (3, 4, "c"),
            (4, 4, ""),
        ]
    );
}

#[test]
fn iteration_matches_python_finditer_spans() {
    // Expected spans were produced with Python `re.finditer(..., re.ASCII)`.
    let cases: &[SpanCase<'_>] = &[
        ("a", "aaaa", &[(0, 1), (1, 2), (2, 3), (3, 4)]),
        ("a*", "ab", &[(0, 1), (1, 1), (2, 2)]),
        (r"\d+", "a12b3", &[(1, 3), (4, 5)]),
        (".*", "ab", &[(0, 2), (2, 2)]),
        (r"\b", "a b", &[(0, 0), (1, 1), (2, 2), (3, 3)]),
        ("a|b", "abba", &[(0, 1), (1, 2), (2, 3), (3, 4)]),
        (r"\s+", "a  b", &[(1, 3)]),
        ("(a)(b)", "abab", &[(0, 2), (2, 4)]),
    ];
    for (pattern, text, expected) in cases {
        let got: Vec<(usize, usize)> = Regex::new(pattern)
            .unwrap()
            .find_iter(text)
            .map(|m| (m.start, m.end))
            .collect();
        assert_eq!(got, *expected, "pattern {pattern:?} on {text:?}");
    }
}

#[test]
fn cross_line_literal_sequence() {
    let text = "a\nb\n";
    let re = Regex::new(r"a\nb").unwrap();
    let m = re.find(text);
    assert_eq!(m.map(|m| m.as_str(text).to_string()), Some("a\nb".into()));
    assert_eq!(re.find_iter(text).count(), 1);
}

#[test]
fn captures_follow_the_path_priority() {
    let text = "xxaaabb";
    let m = Regex::new("(a+)(b+)").unwrap().find(text).unwrap();
    assert_eq!(m.group(1, text), Some("aaa"));
    assert_eq!(m.group(2, text), Some("bb"));
}
