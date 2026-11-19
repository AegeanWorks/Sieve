//! End-to-end tests of the `sieve` binary. No test spawns a shell and no test
//! sleeps; temporary directories are removed with an explicit guard.

use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

fn run(args: &[&str], stdin: Option<&str>) -> (i32, String, String) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_sieve"))
        .args(args)
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("sieve binary must run");
    if let Some(text) = stdin {
        child
            .stdin
            .take()
            .unwrap()
            .write_all(text.as_bytes())
            .unwrap();
    }
    let output = child.wait_with_output().unwrap();
    (
        output.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!("sieve-test-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn write(&self, name: &str, text: &str) -> String {
        let path = self.0.join(name);
        fs::write(&path, text).unwrap();
        path.to_string_lossy().into_owned()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn stdin_search_and_exit_codes() {
    let (code, out, _) = run(&["error"], Some("ok\nerror here\nagain\n"));
    assert_eq!(code, 0);
    assert_eq!(out, "2:error here\n");

    let (code, out, _) = run(&["missing"], Some("ok\nfine\n"));
    assert_eq!(code, 1);
    assert!(out.is_empty());
}

#[test]
fn flags_count_invert_and_fixed_strings() {
    let text = "Alpha\nbeta\nalpha\n";
    let (code, out, _) = run(&["-i", "-c", "alpha"], Some(text));
    assert_eq!(code, 0);
    assert_eq!(out, "2\n");

    let (_, out, _) = run(&["-v", "alpha"], Some(text));
    assert_eq!(out, "1:Alpha\n2:beta\n");

    let (_, out, _) = run(&["-F", "a.c"], Some("a.c\nabc\n"));
    assert_eq!(out, "1:a.c\n");
}

#[test]
fn file_paths_and_files_with_matches() {
    let dir = TempDir::new("paths");
    let a = dir.write("a.txt", "hit\nmiss\n");
    let b = dir.write("b.txt", "nothing\n");
    let (code, out, _) = run(&["-l", "hit", &a, &b], None);
    assert_eq!(code, 0);
    assert_eq!(out, format!("{a}\n"));
}

#[test]
fn directory_walk_is_sorted_and_skips_hidden() {
    let dir = TempDir::new("walk");
    fs::create_dir_all(dir.0.join(".hidden")).unwrap();
    dir.write("b.txt", "needle\n");
    dir.write("a.txt", "needle\n");
    dir.write(".hidden/c.txt", "needle\n");
    let path = dir.0.to_string_lossy().into_owned();
    let (_, out, _) = run(&["-n", "needle", &path], None);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 2);
    assert!(lines[0].contains("a.txt"));
    assert!(lines[1].contains("b.txt"));
}

#[test]
fn json_output_has_stable_keys() {
    let (code, out, _) = run(&["--json", "alpha"], Some("alpha\nno\nalpha beta\n"));
    assert_eq!(code, 0);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 2);
    assert_eq!(
        lines[0],
        r#"{"path":null,"line":1,"text":"alpha","match":"alpha","start":0,"end":5,"groups":["alpha"]}"#
    );
    assert_eq!(
        lines[1],
        r#"{"path":null,"line":3,"text":"alpha beta","match":"alpha","start":0,"end":5,"groups":["alpha"]}"#
    );
}

#[test]
fn json_captures_and_escaping() {
    let (_, out, _) = run(
        &["--json", r"(\w+)@(\w+\.\w+)"],
        Some("mail ada@example.com\n"),
    );
    assert_eq!(
        out.trim_end(),
        r#"{"path":null,"line":1,"text":"mail ada@example.com","match":"ada@example.com","start":5,"end":20,"groups":["ada@example.com","ada","example.com"]}"#
    );

    let (_, out, _) = run(&["--json", "-F", r#"a"b\c"#], Some("a\"b\\c\n"));
    assert!(out.contains(r#""text":"a\"b\\c""#));
    assert!(out.contains(r#""match":"a\"b\\c""#));
}

#[test]
fn json_reports_file_path_and_inverted_lines() {
    let dir = TempDir::new("json");
    let file = dir.write("a.txt", "hit\nmiss\n");
    let (_, out, _) = run(&["--json", "hit", &file], None);
    assert!(out.contains(&format!("\"path\":\"{}\"", json_escape_path(&file))));

    let (_, out, _) = run(&["--json", "-v", "hit"], Some("hit\nmiss\n"));
    assert_eq!(
        out.trim_end(),
        r#"{"path":null,"line":2,"text":"miss","match":null,"start":null,"end":null,"groups":null}"#
    );
}

fn json_escape_path(path: &str) -> String {
    path.replace('\\', "\\\\")
}

#[test]
fn json_rejects_other_output_modes() {
    let (code, _, err) = run(&["--json", "-c", "x"], Some("x\n"));
    assert_eq!(code, 2);
    assert!(err.contains("Why:"));
    assert!(err.contains("Fix:"));
}

#[test]
fn fixed_strings_escape_backslashes() {
    let (code, out, _) = run(&["--json", "-F", "\\"], Some("a\\b\n"));
    assert_eq!(code, 0);
    assert!(out.contains(r#""match":"\\""#));
}

#[test]
fn whole_file_search_spans_lines() {
    let (code, out, _) = run(&["-U", r"a\nb"], Some("x\na\nb\ny\n"));
    assert_eq!(code, 0);
    assert_eq!(out, "2:a\nb\n");

    // The default line-by-line mode cannot match across a newline.
    let (code, out, _) = run(&[r"a\nb"], Some("x\na\nb\ny\n"));
    assert_eq!(code, 1);
    assert!(out.is_empty());

    let (_, out, _) = run(&["-U", "--no-line-number", "-s", r"a.*b"], Some("a1\n2b\n"));
    assert_eq!(out, "a1\n2b\n");
}

#[test]
fn whole_file_json_reports_start_and_end_lines() {
    let (_, out, _) = run(&["-U", "--json", "-s", r"a.*b"], Some("a1\n2b\n"));
    assert_eq!(
        out.trim_end(),
        r#"{"path":null,"line":1,"column":1,"end_line":2,"text":"a1\n2b","match":"a1\n2b","start":0,"end":5,"groups":["a1\n2b"]}"#
    );
}

#[test]
fn whole_file_rejects_line_only_modes() {
    let (code, _, err) = run(&["-U", "-v", "x"], Some("x\n"));
    assert_eq!(code, 2);
    assert!(err.contains("Why:"));
    assert!(err.contains("Fix:"));
}

#[test]
fn repeated_e_patterns_are_ored() {
    let (code, out, _) = run(
        &["--json", "-e", "cat", "-e", "dog"],
        Some("a dog and a cat\n"),
    );
    assert_eq!(code, 0);
    // The earliest match wins across patterns.
    assert!(out.contains(r#""match":"dog""#));

    // On an equal start the first -e pattern wins, like alternation.
    let (_, out, _) = run(&["--json", "-e", "a", "-e", "ab"], Some("ab\n"));
    assert!(out.contains(r#""match":"a""#));
}

#[test]
fn repeated_e_works_with_paths_flags_and_debug() {
    let dir = TempDir::new("multi_e");
    let file = dir.write("a.txt", "cat\ndog\n");
    let (_, out, _) = run(&["-c", "-e", "cat", "-e", "dog", &file], None);
    assert_eq!(out.trim_end(), "2");

    let (_, out, _) = run(&["--json", "-F", "-e", "a.b", "-e", "zzz"], Some("a.b\n"));
    assert!(out.contains(r#""match":"a.b""#));

    let (_, out, _) = run(
        &["-U", "--json", "-e", r"a\nb", "-e", "z"],
        Some("x\na\nb\nz\n"),
    );
    assert_eq!(out.lines().count(), 2);

    let (code, out, _) = run(&["--debug", "-e", "a", "-e", "b"], None);
    assert_eq!(code, 0);
    assert!(out.contains("pattern: a"));
    assert!(out.contains("pattern: b"));
}

#[test]
fn repeated_e_reports_the_offending_pattern() {
    let (code, _, err) = run(&["-e", "a", "-e", "(unclosed"], Some("x\n"));
    assert_eq!(code, 2);
    assert!(err.contains("invalid pattern '(unclosed'"));
}

#[test]
fn pattern_file_patterns_are_ored() {
    let dir = TempDir::new("patfile");
    let patterns = dir.write("patterns.txt", "cat\r\n\r\ndog\n");

    let (code, out, _) = run(&["--json", "-f", &patterns], Some("a dog and a cat\n"));
    assert_eq!(code, 0);
    assert!(out.contains(r#""match":"dog""#));

    // -e patterns come first: on a tie the -e pattern wins.
    let (_, out, _) = run(
        &["--json", "-e", "cat", "-f", &patterns],
        Some("cat\ndog\n"),
    );
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 2);
    assert!(lines[0].contains(r#""match":"cat""#));
    assert!(lines[1].contains(r#""match":"dog""#));

    // Several pattern files extend the same OR set.
    let more = dir.write("more.txt", "bird\n");
    let (_, out, _) = run(&["--json", "-f", &patterns, "-f", &more], Some("a bird\n"));
    assert!(out.contains(r#""match":"bird""#));
}

#[test]
fn pattern_file_keeps_positional_paths_and_flags() {
    let dir = TempDir::new("patfile-path");
    let patterns = dir.write("patterns.txt", "dog\n");
    let source = dir.write("source.txt", "a dog here\n");

    let (_, out, _) = run(&["--json", "-f", &patterns, &source], None);
    assert!(out.contains(&format!("\"path\":\"{}\"", json_escape_path(&source))));

    let literal = dir.write("literal.txt", "a.b\n");
    let (_, out, _) = run(&["--json", "-F", "-f", &literal], Some("a.b\n"));
    assert!(out.contains(r#""match":"a.b""#));

    let (_, out, _) = run(&["--debug", "-f", &patterns], None);
    assert!(out.contains("pattern: dog"));
}

#[test]
fn pattern_file_errors_are_explicit() {
    let dir = TempDir::new("patfile-err");
    let empty = dir.write("empty.txt", "\n\n");
    let (code, _, err) = run(&["-f", &empty], Some("x\n"));
    assert_eq!(code, 2);
    assert!(err.contains("no pattern was given"));

    let missing = dir.0.join("missing.txt").to_string_lossy().into_owned();
    let (code, _, err) = run(&["-f", &missing], Some("x\n"));
    assert_eq!(code, 2);
    assert!(err.contains("cannot read pattern file"));
    assert!(err.contains("Why:"));
    assert!(err.contains("Fix:"));
}

#[test]
fn only_matching_prints_each_match() {
    let (code, out, _) = run(&["-o", r"\d+"], Some("a12b3\n"));
    assert_eq!(code, 0);
    assert_eq!(out, "1:12\n1:3\n");

    let (_, out, _) = run(&["-o", "--no-line-number", r"\d+"], Some("a12b3\n"));
    assert_eq!(out, "12\n3\n");
}

#[test]
fn only_matching_works_with_patterns_and_paths() {
    let (_, out, _) = run(&["-o", "-e", "cat", "-e", "dog"], Some("a dog and a cat\n"));
    assert_eq!(out, "1:dog\n1:cat\n");

    let (_, out, _) = run(&["-o", "-U", r"a\nb"], Some("x\na\nb\n"));
    assert_eq!(out, "2:a\nb\n");

    let dir = TempDir::new("only");
    let first = dir.write("a.txt", "dog\n");
    let second = dir.write("b.txt", "cat\n");
    let (_, out, _) = run(&["-o", "-e", "cat", "-e", "dog", &first, &second], None);
    assert!(out.contains(&format!("{first}:1:dog")));
    assert!(out.contains(&format!("{second}:1:cat")));
}

#[test]
fn only_matching_rejects_conflicting_modes() {
    for args in [
        vec!["-o", "-v", "x"],
        vec!["-o", "-c", "x"],
        vec!["-o", "--json", "x"],
    ] {
        let (code, _, err) = run(&args, Some("x\n"));
        assert_eq!(code, 2);
        assert!(err.contains("Why:"));
        assert!(err.contains("Fix:"));
    }
}

#[test]
fn stats_counts_matches_lines_and_sources() {
    let (code, out, _) = run(&["--stats", r"\d+"], Some("a12b3\nnope\n123\n"));
    assert_eq!(code, 0);
    assert_eq!(
        out,
        "sources searched: 1\nsources with matches: 1\nmatching lines: 2\nmatches: 3\n"
    );

    let (code, out, _) = run(&["--stats", "zzz"], Some("abc\n"));
    assert_eq!(code, 1);
    assert_eq!(
        out,
        "sources searched: 1\nsources with matches: 0\nmatching lines: 0\nmatches: 0\n"
    );
}

#[test]
fn stats_aggregates_across_files_and_whole_file() {
    let dir = TempDir::new("stats");
    let first = dir.write("a.txt", "dog dog\ncat\n");
    let second = dir.write("b.txt", "nothing\n");
    let (code, out, _) = run(
        &["--stats", "-e", "dog", "-e", "cat", &first, &second],
        None,
    );
    assert_eq!(code, 0);
    assert_eq!(
        out,
        "sources searched: 2\nsources with matches: 1\nmatching lines: 2\nmatches: 3\n"
    );

    let (_, out, _) = run(&["--stats", "-U", r"a\nb"], Some("x\na\nb\n"));
    assert_eq!(
        out,
        "sources searched: 1\nsources with matches: 1\nmatching lines: 1\nmatches: 1\n"
    );
}

#[test]
fn stats_rejects_other_output_modes() {
    for args in [
        vec!["--stats", "-c", "x"],
        vec!["--stats", "--json", "x"],
        vec!["--stats", "-o", "x"],
    ] {
        let (code, _, err) = run(&args, Some("x\n"));
        assert_eq!(code, 2);
        assert!(err.contains("Why:"));
        assert!(err.contains("Fix:"));
    }
}

#[test]
fn max_count_limits_results_per_source() {
    let (code, out, _) = run(&["--max-count", "1", r"\d+"], Some("a12b3\n123\n"));
    assert_eq!(code, 0);
    assert_eq!(out, "1:a12b3\n");

    let (_, out, _) = run(
        &["--json", "--max-count", "1", r"\d+"],
        Some("a12b3\n123\n"),
    );
    assert_eq!(out.lines().count(), 1);

    let (_, out, _) = run(&["-o", "--max-count", "2", r"\d+"], Some("a12b3\n"));
    assert_eq!(out, "1:12\n1:3\n");

    // The budget resets for each source.
    let dir = TempDir::new("max");
    let first = dir.write("a.txt", "x\nx\n");
    let second = dir.write("b.txt", "x\n");
    let (_, out, _) = run(&["-o", "--max-count", "1", "x", &first, &second], None);
    assert_eq!(out.lines().count(), 2);
}

#[test]
fn max_count_applies_to_whole_file_count_and_invert() {
    let (_, out, _) = run(&["-U", "--max-count", "1", "x"], Some("x\nx\n"));
    assert_eq!(out, "1:x\n");

    let (_, out, _) = run(&["-c", "--max-count", "1", "x"], Some("x\nx\n"));
    assert_eq!(out, "1\n");

    let (_, out, _) = run(&["-v", "--max-count", "1", "x"], Some("x\na\nb\n"));
    assert_eq!(out, "2:a\n");
}

#[test]
fn max_count_rejects_zero_and_stats() {
    let (code, _, err) = run(&["--max-count", "0", "x"], Some("x\n"));
    assert_eq!(code, 2);
    assert!(err.contains("Why:"));

    let (code, _, err) = run(&["--stats", "--max-count", "1", "x"], Some("x\n"));
    assert_eq!(code, 2);
    assert!(err.contains("Why:"));
}

#[test]
fn files_without_match_lists_only_clean_sources() {
    let dir = TempDir::new("without");
    let hit = dir.write("hit.txt", "has error here\n");
    let miss = dir.write("miss.txt", "all good\n");

    let (code, out, _) = run(&["-L", "error", &hit, &miss], None);
    assert_eq!(code, 0);
    assert_eq!(out, format!("{miss}\n"));

    let (code, out, _) = run(&["-L", "error", &hit], None);
    assert_eq!(code, 1);
    assert!(out.is_empty());

    let (code, out, _) = run(&["-L", "error"], Some("nothing here\n"));
    assert_eq!(code, 0);
    assert_eq!(out, "(standard input)\n");
}

#[test]
fn files_without_match_supports_whole_file() {
    let dir = TempDir::new("without-u");
    let hit = dir.write("hit.txt", "has error here\n");
    let miss = dir.write("miss.txt", "all good\n");
    let (code, out, _) = run(&["-L", "-U", "error", &hit, &miss], None);
    assert_eq!(code, 0);
    assert_eq!(out, format!("{miss}\n"));
}

#[test]
fn files_without_match_rejects_other_modes() {
    for args in [
        vec!["-L", "-l", "x"],
        vec!["-L", "--json", "x"],
        vec!["-L", "--max-count", "1", "x"],
    ] {
        let (code, _, err) = run(&args, Some("x\n"));
        assert_eq!(code, 2);
        assert!(err.contains("Why:"));
        assert!(err.contains("Fix:"));
    }
}

#[test]
fn absolute_anchors_work_in_whole_file_mode() {
    let (code, out, _) = run(&["-U", "-m", r"\Ahead"], Some("head\ntail\n"));
    assert_eq!(code, 0);
    assert_eq!(out, "1:head\n");

    // \A cannot match at a later line start the way ^ does.
    let (code, out, _) = run(&["-U", "-m", r"\Atail"], Some("head\ntail"));
    assert_eq!(code, 1);
    assert!(out.is_empty());

    let (code, out, _) = run(&["-U", "-m", "^tail$"], Some("head\ntail\n"));
    assert_eq!(code, 0);
    assert_eq!(out, "2:tail\n");

    let (_, out, _) = run(&["--debug", r"\Aabc\z"], None);
    assert!(out.contains("assert Start"));
    assert!(out.contains("assert End"));
}

#[test]
fn color_modes_control_ansi_output() {
    let (code, out, _) = run(&["--color", "always", "alpha"], Some("alpha beta\n"));
    assert_eq!(code, 0);
    assert!(out.contains("\x1b[1;31malpha\x1b[0m"));

    let (_, out, _) = run(&["--color", "never", "alpha"], Some("alpha beta\n"));
    assert!(!out.contains('\x1b'));

    // A bare --color keeps the original always-on behaviour.
    let (_, out, _) = run(&["--color", "alpha"], Some("alpha beta\n"));
    assert!(out.contains("\x1b["));

    let (_, out, _) = run(&["--color=always", "alpha"], Some("alpha beta\n"));
    assert!(out.contains("\x1b["));

    // Tests capture stdout, so auto behaves like never here.
    let (_, out, _) = run(&["--color", "auto", "alpha"], Some("alpha beta\n"));
    assert!(!out.contains('\x1b'));
}

#[test]
fn invalid_color_mode_is_reported() {
    let (code, _, err) = run(&["--color=bogus", "x"], Some("x\n"));
    assert_eq!(code, 2);
    assert!(err.contains("unknown colour mode"));
    assert!(err.contains("Why:"));
    assert!(err.contains("Fix:"));
}

#[test]
fn word_regexp_matches_whole_words_only() {
    let (code, out, _) = run(
        &["-o", "--no-line-number", "-w", "cat"],
        Some("cat scatter cat\n"),
    );
    assert_eq!(code, 0);
    assert_eq!(out, "cat\ncat\n");

    // Without -w the substring inside "scatter" also matches.
    let (_, out, _) = run(
        &["-o", "--no-line-number", "cat"],
        Some("cat scatter cat\n"),
    );
    assert_eq!(out, "cat\ncat\ncat\n");

    let (_, out, _) = run(
        &["-o", "--no-line-number", "-w", "-F", "a.b"],
        Some("a.b axb a.b\n"),
    );
    assert_eq!(out, "a.b\na.b\n");

    let (_, out, _) = run(
        &["-o", "--no-line-number", "-w", "-e", "cat", "-e", "dog"],
        Some("cat dog scatter\n"),
    );
    assert_eq!(out, "cat\ndog\n");

    let patterns = TempDir::new("word-pattern");
    let file = patterns.write("patterns.txt", "cat\n");
    let (_, out, _) = run(
        &["-o", "--no-line-number", "-w", "-f", &file],
        Some("cat scatter cat\n"),
    );
    assert_eq!(out, "cat\ncat\n");

    let (_, out, _) = run(
        &["-o", "--no-line-number", "-w", "-U", "cat"],
        Some("cat\nscatter\n"),
    );
    assert_eq!(out, "cat\n");
}

#[test]
fn word_regexp_rejects_line_regexp() {
    let (code, _, err) = run(&["-w", "-x", "cat"], Some("cat\n"));
    assert_eq!(code, 2);
    assert!(err.contains("--word-regexp cannot be combined with --line-regexp"));
    assert!(err.contains("Why:"));
    assert!(err.contains("Fix:"));

    let (_, out, _) = run(&["--debug", "-w", "cat"], None);
    assert!(out.contains("assert WordBoundary"));
}

#[test]
fn no_filename_suppresses_path_prefixes() {
    let dir = TempDir::new("nofname");
    let first = dir.write("a.txt", "error one\nok\n");
    let second = dir.write("b.txt", "error two\n");

    let (_, out, _) = run(&["error", &first, &second], None);
    assert!(out.contains(&format!("{first}:1:error one")));

    let (_, out, _) = run(&["--no-filename", "error", &first, &second], None);
    assert_eq!(out, "1:error one\n1:error two\n");

    let (_, out, _) = run(
        &[
            "--no-filename",
            "--no-line-number",
            "error",
            &first,
            &second,
        ],
        None,
    );
    assert_eq!(out, "error one\nerror two\n");

    let (_, out, _) = run(&["-U", "--no-filename", "error", &first, &second], None);
    assert_eq!(out, "1:error\n1:error\n");

    let (_, out, _) = run(&["-c", "--no-filename", "error", &first, &second], None);
    assert_eq!(out, "1\n1\n");

    let (_, out, _) = run(
        &[
            "-o",
            "--no-line-number",
            "--no-filename",
            "error",
            &first,
            &second,
        ],
        None,
    );
    assert_eq!(out, "error\nerror\n");
}

#[test]
fn no_filename_rejects_name_reporting_modes() {
    for args in [
        vec!["--no-filename", "--json", "x"],
        vec!["--no-filename", "-l", "x"],
        vec!["--no-filename", "-L", "x"],
    ] {
        let (code, _, err) = run(&args, Some("x\n"));
        assert_eq!(code, 2);
        assert!(err.contains("Why:"));
        assert!(err.contains("Fix:"));
    }
}

#[test]
fn null_terminates_output_records() {
    let (code, out, _) = run(&["-0", "error"], Some("error one\nerror two\n"));
    assert_eq!(code, 0);
    assert_eq!(out, "1:error one\x002:error two\x00");

    let (_, out, _) = run(&["-0", "-o", "--no-line-number", r"\d+"], Some("a12b3\n"));
    assert_eq!(out, "12\x003\x00");

    let (_, out, _) = run(&["-0", "--json", "error"], Some("error one\n"));
    assert!(out.ends_with('\0'));
    assert!(out.contains("\"match\":\"error\""));

    let (_, out, _) = run(&["-0", "--stats", "error"], Some("error one\n"));
    assert_eq!(out.matches('\0').count(), 4);

    let (_, out, _) = run(&["-0", "-c", "error"], Some("error one\nerror two\n"));
    assert_eq!(out, "2\0");

    let (_, out, _) = run(&["-0", "-U", "a\nb"], Some("a\nb\n"));
    assert_eq!(out, "1:a\nb\0");
}

#[test]
fn null_terminates_name_lists_and_rejects_context() {
    let dir = TempDir::new("null");
    let hit = dir.write("a.txt", "error here\n");
    let miss = dir.write("b.txt", "all good\n");

    let (_, out, _) = run(&["-0", "-l", "error", &hit, &miss], None);
    assert_eq!(out, format!("{hit}\0"));

    let (_, out, _) = run(&["-0", "-L", "error", &hit, &miss], None);
    assert_eq!(out, format!("{miss}\0"));

    let (code, _, err) = run(&["-0", "-C", "1", "error"], Some("before\nerror\nafter\n"));
    assert_eq!(code, 2);
    assert!(err.contains("--null cannot be combined with context lines"));
}

#[test]
fn max_filesize_skips_large_files_in_directory_walks() {
    let dir = TempDir::new("size");
    let small = dir.write("small.txt", "needle\n");
    let large = dir.write("large.txt", &format!("needle\n{}", "x".repeat(5000)));
    let root = dir.0.to_string_lossy().into_owned();

    let (_, out, _) = run(&["-l", "needle", &root], None);
    assert_eq!(out.lines().count(), 2);

    let (_, out, _) = run(&["-l", "--max-filesize", "100", "needle", &root], None);
    assert_eq!(out.trim_end(), small.as_str());

    let (_, out, _) = run(&["-l", "--max-filesize", "10K", "needle", &root], None);
    assert_eq!(out.lines().count(), 2);

    // An explicit file path is searched regardless of the walker limit.
    let (_, out, _) = run(&["-l", "--max-filesize", "100", "needle", &large], None);
    assert_eq!(out.trim_end(), large.as_str());
}

#[test]
fn max_filesize_reports_invalid_values() {
    let (code, _, err) = run(&["--max-filesize", "10X", "x"], Some("x\n"));
    assert_eq!(code, 2);
    assert!(err.contains("invalid file size"));
    assert!(err.contains("Why:"));
    assert!(err.contains("Fix:"));
}

#[test]
fn empty_matches_are_neither_duplicated_nor_skipped() {
    let (_, out, _) = run(&["-U", "--json", "_*"], Some("c3bb\nb11ca3_a "));
    let starts: Vec<usize> = out
        .lines()
        .filter_map(|line| {
            let tail = line.split("\"start\":").nth(1)?;
            tail.split(',').next()?.parse().ok()
        })
        .collect();
    let unique: std::collections::HashSet<_> = starts.iter().copied().collect();
    assert_eq!(starts.len(), unique.len(), "duplicate empty match emitted");
    assert!(
        out.contains(r#""match":"_""#),
        "the non-empty match was skipped"
    );

    let (_, out, _) = run(&["-U", "--json", r"b*?\w*?"], Some("c 3c1213 _"));
    assert!(out.contains(r#""start":0,"end":0"#));
    assert!(out.contains(r#""match":"c","start":0,"end":1"#));
}

#[test]
fn debug_prints_program() {
    let (code, out, _) = run(&["--debug", "a+"], None);
    assert_eq!(code, 0);
    assert!(out.contains("pattern: a+"));
    assert!(out.contains("split"));
    assert!(out.contains("match"));
}

#[test]
fn bad_pattern_reports_why_and_fix() {
    let (code, _, err) = run(&["(unclosed"], Some("x\n"));
    assert_eq!(code, 2);
    assert!(err.contains("Why:"));
    assert!(err.contains("Fix:"));
}

#[test]
fn pathological_pattern_stays_linear() {
    // A backtracking engine explodes on this input. Sieve must finish quickly.
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let payload = format!("{}b", "a".repeat(4000));
        let result = run(&[r"(a+)+$"], Some(&payload));
        let _ = tx.send(result);
    });
    let (code, _, _) = rx
        .recv_timeout(Duration::from_secs(5))
        .expect("engine must not backtrack exponentially");
    assert_eq!(code, 1);
}
