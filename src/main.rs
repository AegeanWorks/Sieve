//! `sieve` — a small ripgrep-style search CLI built on the Sieve engine.
//!
//! Exit codes: 0 = a match was found, 1 = no match, 2 = an error occurred.

use std::collections::HashSet;
use std::fs;
use std::io::{IsTerminal, Read, Write};
use std::path::{Path, PathBuf};

use sieve::ast::Flags;
use sieve::Match;
use sieve::Regex;

const HELP: &str = "\
Sieve — deterministic, dependency-free regular-expression search

USAGE:
    sieve [OPTIONS] PATTERN [PATH...]
    sieve [OPTIONS] -e PATTERN [PATH...]

With no PATH, Sieve reads standard input. Directories are walked recursively
in sorted order; hidden files and binary files are skipped.

OPTIONS:
    -i, --ignore-case          case-insensitive matching
    -m, --multiline            ^ and $ also match at line boundaries
    -s, --dotall               . also matches newline
    -U, --multiline-search     search each file as one buffer (cross-line matches)
    -n, --line-number          show line numbers (default)
        --no-line-number       hide line numbers
        --no-filename          hide path prefixes in multi-source output
        --max-filesize N       skip files larger than N bytes in directory walks (K/M/G)
    -v, --invert-match         show lines that do not match
    -o, --only-matching        print only the matched text, one match per line
    -c, --count                print a match count per source
    -l, --files-with-matches   print only the names of matching sources
    -L, --files-without-match  print only the names of sources with no matches
    -q, --quiet                no output; exit 0 on a match, 1 otherwise
    -0, --null                 terminate each output record with a NUL byte
        --stats                print aggregate counts instead of matches
        --max-count N          report at most N results per source
    -F, --fixed-strings        treat PATTERN as a literal string
    -w, --word-regexp          match only whole words (adds \\b on both sides)
    -x, --line-regexp          match the whole line
    -A N, --after-context N    show N lines after each match
    -B N, --before-context N   show N lines before each match
    -C N, --context N          show N lines on both sides
    -e PATTERN                 use PATTERN (repeatable; patterns are OR-ed)
    -f FILE, --pattern-file FILE   read one pattern per line from FILE (repeatable)
        --color, --color=MODE  ANSI colour: MODE is always|never|auto (bare = always)
        --json                 one JSON object per matching line
        --debug                print the compiled NFA and exit
    -h, --help                 print this help
    -V, --version              print the version

PATTERN SYNTAX:
    .  [abc]  [a-z]  [^x]  \\d \\D \\w \\W \\s \\S
    ^  $  \\A \\z  \\b \\B  (...)  (?:...)  a|b
    *  +  ?  {m}  {m,}  {m,n}   (append ? for lazy)
    (?i) (?m) (?s) and scoped (?i:...) / (?-i)
    Backreferences and look-around are intentionally unsupported.

EXAMPLES:
    sieve -n 'error|warn' logs/app.log
    sieve -i 'todo' src/
    sieve -c '^\\s*fn ' src/*.rs
    cat file.txt | sieve 'needle'
";

/// Colour policy. `Auto` emits ANSI only when stdout is a terminal.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum ColorMode {
    #[default]
    Never,
    Always,
    Auto,
}

fn parse_color(value: &str) -> ColorMode {
    match value {
        "always" => ColorMode::Always,
        "never" => ColorMode::Never,
        "auto" => ColorMode::Auto,
        other => fail(
            &format!("unknown colour mode '{other}'"),
            "only always, never and auto are supported",
            "pass --color always, --color never or --color auto",
        ),
    }
}

#[derive(Default)]
struct Options {
    ignore_case: bool,
    multi_line: bool,
    dot_all: bool,
    line_number: bool,
    no_filename: bool,
    invert: bool,
    only_matching: bool,
    stats: bool,
    max_count: Option<usize>,
    max_filesize: Option<u64>,
    count: bool,
    files_only: bool,
    files_without_match: bool,
    quiet: bool,
    null: bool,
    fixed: bool,
    word_regexp: bool,
    line_regexp: bool,
    color: ColorMode,
    json: bool,
    whole_file: bool,
    debug: bool,
    before: usize,
    after: usize,
    patterns: Vec<String>,
    pattern_files: Vec<String>,
    paths: Vec<String>,
}

fn fail(message: &str, why: &str, fix: &str) -> ! {
    eprintln!("sieve: error: {message}");
    eprintln!("Why: {why}");
    eprintln!("Fix: {fix}");
    std::process::exit(2);
}

/// Write one output record, newline- or NUL-terminated.
fn emit(record: &str, null: bool) {
    if null {
        print!("{record}\0");
    } else {
        println!("{record}");
    }
}

fn take_value(args: &[String], index: &mut usize, flag: &str) -> String {
    *index += 1;
    match args.get(*index) {
        Some(value) => value.clone(),
        None => fail(
            &format!("{flag} needs a value"),
            "a flag that takes a number or pattern was left without one",
            &format!("pass a value, e.g. {flag} 3"),
        ),
    }
}

fn parse_number(value: &str, flag: &str) -> usize {
    value.parse().unwrap_or_else(|_| {
        fail(
            &format!("{flag} expects a non-negative integer, got '{value}'"),
            "context sizes must be whole numbers",
            &format!("pass a number, e.g. {flag} 2"),
        )
    })
}

/// Parse a byte size with an optional K/M/G suffix (case-insensitive, an
/// optional trailing `B` is accepted).
fn parse_size(value: &str) -> u64 {
    let trimmed = value.strip_suffix(['B', 'b']).unwrap_or(value);
    let (digits, multiplier) = match trimmed.chars().last() {
        Some('K' | 'k') => (&trimmed[..trimmed.len() - 1], 1024u64),
        Some('M' | 'm') => (&trimmed[..trimmed.len() - 1], 1024u64 * 1024),
        Some('G' | 'g') => (&trimmed[..trimmed.len() - 1], 1024u64 * 1024 * 1024),
        _ => (trimmed, 1u64),
    };
    let parsed = digits.parse::<u64>().unwrap_or_else(|_| {
        fail(
            &format!("invalid file size '{value}'"),
            "sizes must be a number with an optional K, M or G suffix",
            "pass a value such as 1024, 10K or 2M",
        )
    });
    match parsed.checked_mul(multiplier) {
        Some(size) => size,
        None => fail(
            &format!("file size '{value}' is too large"),
            "the value overflows a 64-bit byte count",
            "pass a smaller size",
        ),
    }
}

fn parse_args() -> Options {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut opts = Options {
        line_number: true,
        ..Options::default()
    };
    let mut i = 0;
    let mut positional_only = false;
    while i < args.len() {
        let arg = &args[i];
        if positional_only {
            push_operand(&mut opts, arg);
            i += 1;
            continue;
        }
        match arg.as_str() {
            "--" => positional_only = true,
            "-i" | "--ignore-case" => opts.ignore_case = true,
            "-m" | "--multiline" => opts.multi_line = true,
            "-s" | "--dotall" => opts.dot_all = true,
            "-U" | "--multiline-search" => opts.whole_file = true,
            "-n" | "--line-number" => opts.line_number = true,
            "--no-line-number" => opts.line_number = false,
            "--no-filename" => opts.no_filename = true,
            "--max-filesize" => {
                let value = take_value(&args, &mut i, arg);
                opts.max_filesize = Some(parse_size(&value));
            }
            "-v" | "--invert-match" => opts.invert = true,
            "-o" | "--only-matching" => opts.only_matching = true,
            "-c" | "--count" => opts.count = true,
            "-l" | "--files-with-matches" => opts.files_only = true,
            "-L" | "--files-without-match" => opts.files_without_match = true,
            "-q" | "--quiet" => opts.quiet = true,
            "-0" | "--null" => opts.null = true,
            "--stats" => opts.stats = true,
            "--max-count" => {
                let value = take_value(&args, &mut i, arg);
                opts.max_count = Some(parse_number(&value, arg));
            }
            "-F" | "--fixed-strings" => opts.fixed = true,
            "-w" | "--word-regexp" => opts.word_regexp = true,
            "-x" | "--line-regexp" => opts.line_regexp = true,
            // Consume only a known mode word; otherwise this is the bare flag
            // and the next operand is the pattern.
            "--color" => match args.get(i + 1).filter(|value| {
                !value.starts_with('-') && matches!(value.as_str(), "always" | "never" | "auto")
            }) {
                Some(value) => {
                    opts.color = parse_color(value);
                    i += 1;
                }
                None => opts.color = ColorMode::Always,
            },
            other if other.starts_with("--color=") => {
                let value = other.strip_prefix("--color=").unwrap_or("");
                opts.color = parse_color(value);
            }
            "--json" => opts.json = true,
            "--debug" => opts.debug = true,
            "-h" | "--help" => {
                print!("{HELP}");
                std::process::exit(0);
            }
            "-V" | "--version" => {
                println!("sieve {}", env!("CARGO_PKG_VERSION"));
                std::process::exit(0);
            }
            "-C" | "--context" => {
                let value = take_value(&args, &mut i, arg);
                let n = parse_number(&value, arg);
                opts.before = n;
                opts.after = n;
            }
            "-A" | "--after-context" => {
                let value = take_value(&args, &mut i, arg);
                opts.after = parse_number(&value, arg);
            }
            "-B" | "--before-context" => {
                let value = take_value(&args, &mut i, arg);
                opts.before = parse_number(&value, arg);
            }
            "-e" => {
                let value = take_value(&args, &mut i, arg);
                opts.patterns.push(value);
            }
            "-f" | "--pattern-file" => {
                let value = take_value(&args, &mut i, arg);
                opts.pattern_files.push(value);
            }
            other if other.starts_with('-') => fail(
                &format!("unknown option '{other}'"),
                "the option is not part of Sieve's interface",
                "run 'sieve --help' to see the supported options",
            ),
            other => push_operand(&mut opts, other),
        }
        i += 1;
    }
    opts
}

fn push_operand(opts: &mut Options, value: &str) {
    if opts.patterns.is_empty() && opts.pattern_files.is_empty() {
        opts.patterns.push(value.to_string());
    } else {
        opts.paths.push(value.to_string());
    }
}

/// Read patterns from a file, one per line. Blank lines are skipped and a
/// trailing `\r` is removed so CRLF files work on every platform.
fn read_pattern_file(path: &str) -> Vec<String> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(err) => fail(
            &format!("cannot read pattern file '{path}': {err}"),
            "the pattern file could not be opened",
            "check the path and file permissions, then try again",
        ),
    };
    let text = String::from_utf8_lossy(&bytes);
    text.lines()
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect()
}

fn escape_literal(text: &str) -> String {
    let mut out = String::with_capacity(text.len() * 2);
    for ch in text.chars() {
        if r"\.+*?()|[]{}^$-\".contains(ch) {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

/// Best match across all compiled patterns at or after `offset`. Patterns are
/// tried in order: the first one matching at the earliest position wins, which
/// mirrors leftmost-first alternation.
fn find_best_from(regexes: &[Regex], text: &str, offset: usize) -> Option<Match> {
    let mut best: Option<Match> = None;
    for regex in regexes {
        if let Some(m) = regex.find_from(text, offset) {
            if best.as_ref().is_none_or(|old| m.start < old.start) {
                best = Some(m);
            }
        }
    }
    best
}

fn find_best_at(regexes: &[Regex], text: &str, offset: usize) -> Option<Match> {
    let mut best: Option<Match> = None;
    for regex in regexes {
        if let Some(m) = regex.find_nonempty_at(text, offset) {
            if best.as_ref().is_none_or(|old| m.start < old.start) {
                best = Some(m);
            }
        }
    }
    best
}

/// Non-overlapping matches across all patterns, advancing past empty matches
/// so the loop always terminates.
fn collect_matches(regexes: &[Regex], text: &str) -> Vec<Match> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos <= text.len() {
        let Some(m) = find_best_from(regexes, text, pos) else {
            break;
        };
        let (start, end) = (m.start, m.end);
        out.push(m);
        // Advance past an empty match by one character. The decision must use
        // the match's own start, not the search offset: the first match from an
        // offset can begin later and still be empty.
        if end == start {
            // A backtracking engine retries the same position for a non-empty
            // match after reporting an empty one; do the same here.
            if let Some(longer) = find_best_at(regexes, text, start) {
                pos = longer.end;
                out.push(longer);
                continue;
            }
            let step = text[end..].chars().next().map_or(1, |c| c.len_utf8());
            pos = end + step;
        } else {
            pos = end;
        }
    }
    out
}

struct Source {
    name: String,
    /// The unmodified source text, used for whole-file searches.
    text: String,
    lines: Vec<String>,
    stdin: bool,
}

fn split_lines(text: &str) -> Vec<String> {
    text.lines().map(|line| line.to_string()).collect()
}

fn read_source(path: &Path) -> Option<Source> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(err) => fail(
            &format!("cannot read '{}': {err}", path.display()),
            "the path exists but cannot be opened",
            "check the file permissions and try again",
        ),
    };
    if bytes.contains(&0) {
        return None; // binary
    }
    let text = String::from_utf8_lossy(&bytes);
    let lines = split_lines(&text);
    Some(Source {
        name: path.to_string_lossy().into_owned(),
        text: text.into_owned(),
        lines,
        stdin: false,
    })
}

fn walk_dir(dir: &Path, out: &mut Vec<PathBuf>, max_filesize: Option<u64>) {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(err) => fail(
            &format!("cannot list '{}': {err}", dir.display()),
            "the directory cannot be read",
            "check the directory permissions and try again",
        ),
    };
    let mut paths: Vec<PathBuf> = entries
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .collect();
    paths.sort();
    for path in paths {
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if name.starts_with('.') {
            continue;
        }
        let meta = match fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(_) => continue,
        };
        if meta.file_type().is_dir() {
            walk_dir(&path, out, max_filesize);
        } else if meta.file_type().is_file() {
            if max_filesize.is_some_and(|limit| meta.len() > limit) {
                continue;
            }
            out.push(path);
        }
    }
}

fn collect_sources(paths: &[String], max_filesize: Option<u64>) -> Vec<Source> {
    if paths.is_empty() {
        let mut bytes = Vec::new();
        if let Err(err) = std::io::stdin().read_to_end(&mut bytes) {
            fail(
                &format!("cannot read standard input: {err}"),
                "stdin could not be read",
                "pipe a file into sieve or pass a path",
            );
        }
        let text = String::from_utf8_lossy(&bytes);
        let lines = split_lines(&text);
        return vec![Source {
            name: "(standard input)".to_string(),
            text: text.into_owned(),
            lines,
            stdin: true,
        }];
    }

    let mut files = Vec::new();
    for raw in paths {
        let path = Path::new(raw);
        let meta = match fs::symlink_metadata(path) {
            Ok(meta) => meta,
            Err(err) => fail(
                &format!("no such path '{raw}': {err}"),
                "the path does not exist or cannot be inspected",
                "check the spelling and try again",
            ),
        };
        if meta.is_dir() {
            walk_dir(path, &mut files, max_filesize);
        } else {
            files.push(path.to_path_buf());
        }
    }

    files.iter().filter_map(|path| read_source(path)).collect()
}

fn prefix(
    source: &Source,
    opts: &Options,
    show_path: bool,
    line_no: usize,
    context: bool,
) -> String {
    let sep = if context { '-' } else { ':' };
    let mut out = String::new();
    if show_path {
        out.push_str(&source.name);
        out.push(sep);
    }
    if opts.line_number {
        out.push_str(&line_no.to_string());
        out.push(sep);
    }
    out
}

fn render_line(line: &str, matched: Option<&Match>, color: bool) -> String {
    if !color {
        return line.to_string();
    }
    match matched {
        Some(m) => {
            let mut out = String::with_capacity(line.len() + 16);
            out.push_str(&line[..m.start]);
            out.push_str("\x1b[1;31m");
            out.push_str(&line[m.start..m.end]);
            out.push_str("\x1b[0m");
            out.push_str(&line[m.end..]);
            out
        }
        None => line.to_string(),
    }
}

/// Convert a byte offset into a 1-based line and byte column.
fn line_col(text: &str, byte_offset: usize) -> (usize, usize) {
    let before = &text[..byte_offset.min(text.len())];
    let line = before.bytes().filter(|&byte| byte == b'\n').count() + 1;
    let column = before
        .rfind('\n')
        .map_or(before.len(), |index| before.len() - index - 1)
        + 1;
    (line, column)
}

fn print_whole_text(
    source: &Source,
    matches: &[Match],
    show_path: bool,
    line_number: bool,
    null: bool,
) {
    for m in matches {
        let (line, _) = line_col(&source.text, m.start);
        let mut prefix = String::new();
        if show_path {
            prefix.push_str(&source.name);
            prefix.push(':');
        }
        if line_number {
            prefix.push_str(&line.to_string());
            prefix.push(':');
        }
        emit(&format!("{prefix}{}", &source.text[m.start..m.end]), null);
    }
}

/// grep-style `-o`: print every match, one per line, with optional prefixes.
fn print_only_line(source: &Source, per_line: &[Vec<Match>], opts: &Options, show_path: bool) {
    for (index, matches) in per_line.iter().enumerate() {
        for m in matches {
            let mut prefix = String::new();
            if show_path {
                prefix.push_str(&source.name);
                prefix.push(':');
            }
            if opts.line_number {
                prefix.push_str(&(index + 1).to_string());
                prefix.push(':');
            }
            emit(
                &format!("{prefix}{}", &source.lines[index][m.start..m.end]),
                opts.null,
            );
        }
    }
}

fn print_only_whole(source: &Source, matches: &[Match], opts: &Options, show_path: bool) {
    for m in matches {
        let (line, _) = line_col(&source.text, m.start);
        let mut prefix = String::new();
        if show_path {
            prefix.push_str(&source.name);
            prefix.push(':');
        }
        if opts.line_number {
            prefix.push_str(&line.to_string());
            prefix.push(':');
        }
        emit(
            &format!("{prefix}{}", &source.text[m.start..m.end]),
            opts.null,
        );
    }
}

/// Aggregate counts for `--stats`, in a fixed, machine-friendly order.
#[derive(Default)]
struct Stats {
    sources: usize,
    sources_with_matches: usize,
    matching_lines: usize,
    matches: usize,
}

fn add_stats(regexes: &[Regex], source: &Source, whole_file: bool, stats: &mut Stats) {
    if whole_file {
        let matches = collect_matches(regexes, &source.text);
        stats.matches += matches.len();
        let lines: HashSet<usize> = matches
            .iter()
            .map(|m| line_col(&source.text, m.start).0)
            .collect();
        stats.matching_lines += lines.len();
        if !matches.is_empty() {
            stats.sources_with_matches += 1;
        }
    } else {
        let mut has_match = false;
        for line in &source.lines {
            let matches = collect_matches(regexes, line);
            if !matches.is_empty() {
                has_match = true;
                stats.matching_lines += 1;
            }
            stats.matches += matches.len();
        }
        if has_match {
            stats.sources_with_matches += 1;
        }
    }
}

fn print_stats(stats: &Stats, null: bool) {
    emit(&format!("sources searched: {}", stats.sources), null);
    emit(
        &format!("sources with matches: {}", stats.sources_with_matches),
        null,
    );
    emit(&format!("matching lines: {}", stats.matching_lines), null);
    emit(&format!("matches: {}", stats.matches), null);
}

fn print_whole_json(source: &Source, matches: &[Match], null: bool) {
    let path = if source.stdin {
        "null".to_string()
    } else {
        format!("\"{}\"", json_escape(&source.name))
    };
    for m in matches {
        let (line, column) = line_col(&source.text, m.start);
        let (end_line, _) = line_col(&source.text, m.end);
        let matched = json_escape(&source.text[m.start..m.end]);
        let groups: Vec<String> = m
            .groups
            .iter()
            .map(|group| match group {
                Some((start, end)) => {
                    format!("\"{}\"", json_escape(&source.text[*start..*end]))
                }
                None => "null".to_string(),
            })
            .collect();
        emit(
            &format!(
                "{{\"path\":{path},\"line\":{line},\"column\":{column},\"end_line\":{end_line},\
                 \"text\":\"{matched}\",\"match\":\"{matched}\",\"start\":{},\"end\":{},\"groups\":[{}]}}",
                m.start,
                m.end,
                groups.join(",")
            ),
            null,
        );
    }
}

fn print_normal(
    source: &Source,
    matches: &[Option<Match>],
    selected: &[bool],
    opts: &Options,
    show_path: bool,
    color: bool,
) {
    let is_context = opts.before > 0 || opts.after > 0;
    let mut previous_end = 0usize;
    let mut first_block = true;

    for (idx, hit) in matches.iter().enumerate() {
        if !selected[idx] {
            continue;
        }
        let start = idx.saturating_sub(opts.before);
        let end = (idx + opts.after + 1).min(source.lines.len());
        if is_context {
            if !first_block && start > previous_end {
                emit("--", opts.null);
            }
            first_block = false;
            for line_idx in start..end {
                let sep = if line_idx == idx { ':' } else { '-' };
                let mut p = String::new();
                if show_path {
                    p.push_str(&source.name);
                    p.push(sep);
                }
                if opts.line_number {
                    p.push_str(&(line_idx + 1).to_string());
                    p.push(sep);
                }
                let matched = if line_idx == idx { hit.as_ref() } else { None };
                emit(
                    &format!(
                        "{p}{}",
                        render_line(&source.lines[line_idx], matched, color)
                    ),
                    opts.null,
                );
            }
            previous_end = end;
        } else {
            let p = prefix(source, opts, show_path, idx + 1, false);
            emit(
                &format!(
                    "{p}{}",
                    render_line(&source.lines[idx], hit.as_ref(), color)
                ),
                opts.null,
            );
        }
    }
}

/// Escape a string for use as a JSON string literal. UTF-8 passes through;
/// only quotes, backslashes and control characters need encoding.
fn json_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

/// Emit one JSON object per matching line. Every object has the same keys so
/// downstream tools can parse a stream without special cases.
fn print_json(source: &Source, matches: &[Option<Match>], selected: &[bool], null: bool) {
    let path = if source.stdin {
        "null".to_string()
    } else {
        format!("\"{}\"", json_escape(&source.name))
    };
    for (idx, hit) in matches.iter().enumerate() {
        if !selected[idx] {
            continue;
        }
        let line = idx + 1;
        let text = json_escape(&source.lines[idx]);
        match hit {
            Some(m) => {
                let matched = json_escape(&source.lines[idx][m.start..m.end]);
                let groups: Vec<String> = m
                    .groups
                    .iter()
                    .map(|group| match group {
                        Some((start, end)) => {
                            format!("\"{}\"", json_escape(&source.lines[idx][*start..*end]))
                        }
                        None => "null".to_string(),
                    })
                    .collect();
                emit(
                    &format!(
                        "{{\"path\":{path},\"line\":{line},\"text\":\"{text}\",\
                         \"match\":\"{matched}\",\"start\":{},\"end\":{},\"groups\":[{}]}}",
                        m.start,
                        m.end,
                        groups.join(",")
                    ),
                    null,
                );
            }
            None => emit(
                &format!(
                    "{{\"path\":{path},\"line\":{line},\"text\":\"{text}\",\
                     \"match\":null,\"start\":null,\"end\":null,\"groups\":null}}"
                ),
                null,
            ),
        }
    }
}

fn main() {
    let opts = parse_args();
    if opts.whole_file
        && (opts.invert
            || opts.line_regexp
            || opts.color != ColorMode::Never
            || opts.count
            || opts.files_only
            || opts.quiet
            || opts.before > 0
            || opts.after > 0)
    {
        fail(
            "--multiline-search cannot be combined with line-only or single-line output modes",
            "whole-file matches can span lines, so those modes have no unambiguous meaning",
            "use -U with a pattern, optional flags (-i, -m, -s, -F, --json) and paths",
        );
    }
    if opts.json
        && (opts.count
            || opts.files_only
            || opts.quiet
            || opts.color != ColorMode::Never
            || opts.before > 0
            || opts.after > 0)
    {
        fail(
            "--json cannot be combined with count, files-with-matches, quiet, color or context",
            "those modes have their own output formats and would make the JSON stream ambiguous",
            "run --json alone with a pattern and optional paths",
        );
    }
    if opts.null && (opts.before > 0 || opts.after > 0) {
        fail(
            "--null cannot be combined with context lines",
            "context blocks are multi-line and have no unambiguous NUL-terminated form",
            "use --null without -A, -B or -C",
        );
    }
    if opts.no_filename && (opts.json || opts.files_only || opts.files_without_match) {
        fail(
            "--no-filename cannot be combined with name-listing or JSON output",
            "those modes report source names by definition, so hiding them would make the output empty",
            "use --no-filename with text output, -o, -c or --stats",
        );
    }
    if opts.word_regexp && opts.line_regexp {
        fail(
            "--word-regexp cannot be combined with --line-regexp",
            "word boundaries and whole-line anchors impose incompatible shapes on the pattern",
            "use -w to match whole words or -x to match whole lines",
        );
    }
    if opts.files_without_match
        && (opts.files_only
            || opts.invert
            || opts.count
            || opts.quiet
            || opts.color != ColorMode::Never
            || opts.json
            || opts.only_matching
            || opts.stats
            || opts.max_count.is_some()
            || opts.before > 0
            || opts.after > 0)
    {
        fail(
            "--files-without-match cannot be combined with other output modes",
            "listing non-matching sources has its own output format",
            "use -L with a pattern and paths (optionally -i, -F, -m, -s, -U)",
        );
    }
    if let Some(limit) = opts.max_count {
        if limit == 0 {
            fail(
                "--max-count must be at least 1",
                "a zero limit would silently hide every match",
                "pass a positive number, e.g. --max-count 5",
            );
        }
        if opts.stats {
            fail(
                "--max-count cannot be combined with --stats",
                "a limited report and an aggregate total would disagree",
                "use either --stats or --max-count",
            );
        }
    }
    if opts.only_matching
        && (opts.invert
            || opts.count
            || opts.files_only
            || opts.quiet
            || opts.color != ColorMode::Never
            || opts.json
            || opts.before > 0
            || opts.after > 0)
    {
        fail(
            "--only-matching cannot be combined with invert, count, files, quiet, colour, JSON or context",
            "those modes describe lines or a different output format, not individual matches",
            "use -o with a pattern, optional flags (-i, -F, -m, -s, -U) and paths",
        );
    }
    if opts.stats
        && (opts.invert
            || opts.count
            || opts.files_only
            || opts.quiet
            || opts.color != ColorMode::Never
            || opts.json
            || opts.only_matching
            || opts.before > 0
            || opts.after > 0)
    {
        fail(
            "--stats cannot be combined with other output modes",
            "a summary replaces match output, so combining modes would be ambiguous",
            "use --stats with a pattern, optional flags (-i, -F, -m, -s, -U) and paths",
        );
    }
    let mut raw_patterns = opts.patterns.clone();
    for path in &opts.pattern_files {
        raw_patterns.extend(read_pattern_file(path));
    }
    if raw_patterns.is_empty() {
        fail(
            "no pattern was given",
            "Sieve needs an expression to search for",
            "run 'sieve PATTERN [PATH...]', use -e/-f, or run 'sieve --help'",
        );
    }

    let flags = Flags {
        ignore_case: opts.ignore_case,
        multi_line: opts.multi_line,
        dot_all: opts.dot_all,
    };
    let mut regexes = Vec::with_capacity(raw_patterns.len());
    for raw_pattern in &raw_patterns {
        let mut pattern = if opts.fixed {
            escape_literal(raw_pattern)
        } else {
            raw_pattern.clone()
        };
        if opts.line_regexp {
            pattern = format!("^(?:{pattern})$");
        }
        if opts.word_regexp {
            pattern = format!(r"\b(?:{pattern})\b");
        }
        match Regex::with_flags(&pattern, flags) {
            Ok(regex) => regexes.push((pattern, regex)),
            Err(err) => fail(
                &format!("invalid pattern '{pattern}': {err}"),
                "the expression could not be parsed into an NFA",
                "check the syntax near the reported column; escape literal metacharacters with '\\'",
            ),
        }
    }

    if opts.debug {
        for (pattern, regex) in &regexes {
            println!("pattern: {pattern}");
            print!("{}", regex.debug_program());
        }
        return;
    }
    let regexes: Vec<Regex> = regexes.into_iter().map(|(_, regex)| regex).collect();

    let use_color = match opts.color {
        ColorMode::Always => true,
        ColorMode::Never => false,
        ColorMode::Auto => std::io::stdout().is_terminal(),
    };
    let sources = collect_sources(&opts.paths, opts.max_filesize);
    let show_path = sources.len() > 1 && !opts.no_filename;
    let mut any_match = false;
    let mut stats = Stats {
        sources: sources.len(),
        ..Stats::default()
    };

    for source in &sources {
        if opts.stats {
            add_stats(&regexes, source, opts.whole_file, &mut stats);
            continue;
        }
        if opts.files_without_match {
            let has_match = if opts.whole_file {
                !collect_matches(&regexes, &source.text).is_empty()
            } else {
                source
                    .lines
                    .iter()
                    .any(|line| find_best_from(&regexes, line, 0).is_some())
            };
            if !has_match {
                emit(&source.name, opts.null);
                any_match = true;
            }
            continue;
        }

        if opts.whole_file {
            let mut matches = collect_matches(&regexes, &source.text);
            if !matches.is_empty() {
                any_match = true;
            }
            if let Some(limit) = opts.max_count {
                matches.truncate(limit);
            }
            if opts.only_matching {
                print_only_whole(source, &matches, &opts, show_path);
            } else if opts.json {
                print_whole_json(source, &matches, opts.null);
            } else {
                print_whole_text(source, &matches, show_path, opts.line_number, opts.null);
            }
            continue;
        }

        if opts.only_matching {
            let mut per_line = Vec::with_capacity(source.lines.len());
            let mut remaining = opts.max_count;
            for line in &source.lines {
                let mut found = collect_matches(&regexes, line);
                if let Some(limit) = &mut remaining {
                    let take = (*limit).min(found.len());
                    found.truncate(take);
                    *limit -= take;
                }
                per_line.push(found);
            }
            if per_line.iter().any(|matches| !matches.is_empty()) {
                any_match = true;
            }
            print_only_line(source, &per_line, &opts, show_path);
            continue;
        }

        let hits: Vec<Option<Match>> = source
            .lines
            .iter()
            .map(|line| find_best_from(&regexes, line, 0))
            .collect();
        let mut remaining = opts.max_count;
        let selected: Vec<bool> = hits
            .iter()
            .map(|hit| {
                if hit.is_some() == opts.invert {
                    return false;
                }
                match &mut remaining {
                    Some(limit) if *limit == 0 => false,
                    Some(limit) => {
                        *limit -= 1;
                        true
                    }
                    None => true,
                }
            })
            .collect();
        let matched_lines = selected.iter().filter(|&&chosen| chosen).count();
        if matched_lines > 0 {
            any_match = true;
        }

        if opts.quiet {
            continue;
        }
        if opts.files_only {
            if matched_lines > 0 {
                emit(&source.name, opts.null);
            }
            continue;
        }
        if opts.count {
            if show_path {
                emit(&format!("{}:{matched_lines}", source.name), opts.null);
            } else {
                emit(&matched_lines.to_string(), opts.null);
            }
            continue;
        }
        if opts.json {
            print_json(source, &hits, &selected, opts.null);
        } else {
            print_normal(source, &hits, &selected, &opts, show_path, use_color);
        }
    }

    if opts.stats {
        any_match = stats.matches > 0;
        print_stats(&stats, opts.null);
    }
    // NUL-terminated records contain no newline, so an explicit flush is
    // needed before bypassing destructors with process::exit.
    let _ = std::io::stdout().flush();
    std::process::exit(if any_match { 0 } else { 1 });
}
