# Sieve

<!-- aegean:media:start -->
<p align="center"><img src="assets/social-preview.svg" alt="Sieve social preview" width="100%"></p>
<p align="center"><a href="LICENSE"><img src="https://img.shields.io/badge/license-AL--1.1-2f9e44" alt="License"></a> <a href="https://github.com/AegeanWorks/AIKit"><img src="https://img.shields.io/badge/AIKit-integrated-6f42c1" alt="AIKit Integrated"></a></p>
<!-- aegean:media:end -->


Sieve is a zero-dependency, deterministic regular-expression engine and ripgrep-like CLI written in Rust, with inspectable matching, a small pattern language and no network calls.

> **Archived**: Archived by request on 2026-11-19; the project is retired and not under active development (archived 2026-11-19). This project is read-only; its GitHub repository is archived.

## ⚡ 30-Second Cold-Start Quick Reference

- **Runtime Prerequisites**: Rust 1.70+ (`rustup`). On this host the pinned GNU toolchain in `rust-toolchain.toml` is used because no MSVC `link.exe` is installed. No crates, no runtime, no account. If `cargo` is not on PATH, add `%USERPROFILE%\.cargo\bin` to it before running the gate from AIKit.
- **Canonical Regression Shield Gate**:
  ```bash
  cargo test
  ```
- **Try it**:
  ```bash
  cargo build --release
  echo "error: disk full" | ./target/release/sieve 'error|warn'
  ```

### 🛠️ AIKit Commands (run from the AIKit folder)
| Role | Command |
|---|---|
| Status, task and gates | `python aikit.py status sieve` |
| Phase 4: every gate | `python aikit.py check sieve` |
| Repair memory and map, then check | `python aikit.py fix sieve` |
| Resume an interrupted task | `python aikit.py resume sieve` |

## Why another regex engine?

AegeanWorks has no regex or text-search project. Sieve fills that gap with a
local-first tool that is small enough to read end to end and predictable enough
to trust:

- **No dependencies.** The parser, compiler and VM are all hand-written with
  the Rust standard library. `Cargo.lock` contains only this crate.
- **No catastrophic backtracking.** Patterns compile to a Thompson NFA and run
  on a Pike VM. Work is bounded by `input length × program size`, so a pattern
  like `(a+)+$` cannot hang on a long run of `a`s.
- **Deterministic output.** Directory walks are sorted, colours are opt-in, and
  the same input always produces byte-identical output. `sieve --debug` prints
  the compiled program so a match can be audited instruction by instruction.
- **Inspectable state.** Capture slots, priorities and flags are explicit in
  the code and in the debug listing.

## Pattern language

| Syntax | Meaning |
|---|---|
| `a` | literal character |
| `.` | any character except `\n` (with `-s` / `(?s)`, including `\n`) |
| `[abc]`, `[a-z]`, `[^x]` | bracket class, ranges, negation |
| `\d \D \w \W \s \S` | ASCII digit / word / whitespace shorthands and negations |
| `^`, `$` | start / end of input (with `-m`, start / end of line) |
| `\A`, `\z` | absolute start / end of input, never affected by `-m` |
| `\b`, `\B` | word boundary, non-boundary |
| `(...)`, `(?:...)` | capturing group, non-capturing group |
| `a\|b` | alternation (leftmost branch wins) |
| `* + ? {m} {m,} {m,n}` | quantifiers; append `?` for lazy (`*?`, `+?`, `{1,3}?`) |
| `\n \r \t \f \v \0` | control escapes; `\x` escapes any literal metacharacter |
| `(?i)`, `(?m)`, `(?s)` | inline flags; `(?i:...)` scopes, `(?-i)` disables |

**Not supported on purpose:** backreferences and look-around. They need state
outside the NFA and would break the linear-time guarantee; Sieve reports a
clear parse error instead of silently mis-compiling them.

## CLI

```
sieve [OPTIONS] PATTERN [PATH...]
sieve [OPTIONS] -e PATTERN [PATH...]
```

With no `PATH`, Sieve reads standard input. A `PATH` may be a file or a
directory; directories are walked recursively in sorted order, skipping hidden
entries and binary files.

| Option | Effect |
|---|---|
| `-i, --ignore-case` | case-insensitive matching |
| `-m, --multiline` | `^` / `$` also match at line boundaries |
| `-s, --dotall` | `.` also matches newline |
| `-U, --multiline-search` | search each source as one buffer, so matches can span lines |
| `-n, --line-number` | show line numbers (default); `--no-line-number` hides them |
| `--no-filename` | hide path prefixes when searching several sources |
| `--max-filesize N` | skip files larger than N bytes in directory walks (K/M/G suffixes) |
| `-v, --invert-match` | show non-matching lines |
| `-o, --only-matching` | print every match, one per line, instead of the source line |
| `-c, --count` | count matching lines per source |
| `-l, --files-with-matches` | list sources with at least one match |
| `-L, --files-without-match` | list sources with no matches |
| `-q, --quiet` | no output; exit 0 on a match |
| `-0, --null` | terminate each output record with a NUL byte |
| `--stats` | print aggregate counts instead of matches |
| `--max-count N` | report at most N results per source |
| `-F, --fixed-strings` | treat the pattern as a literal string |
| `-w, --word-regexp` | match only whole words (adds `\b` on both sides) |
| `-x, --line-regexp` | match the whole line |
| `-A/-B/-C N` | lines of context after / before / around a match |
| `-e PATTERN` | supply a pattern; repeatable, patterns are OR-ed |
| `-f FILE, --pattern-file FILE` | read one pattern per line from `FILE`; repeatable |
| `--color`, `--color=MODE` | ANSI colour; MODE is `always`/`never`/`auto` (bare flag = `always`) |
| `--json` | one JSON object per matching line (see below) |
| `--debug` | print the compiled NFA and exit |

`-e` may be repeated: `sieve -e cat -e dog logs/` searches for either pattern.
Across patterns the match with the earliest start wins; when two patterns start
at the same position the first `-e` wins, mirroring alternation. All patterns
share the CLI flags (`-F`, `-x`, `-i`, `-m`, `-s`) and `--debug` prints each
compiled program.

Patterns can also come from files with `-f` (one pattern per line). Blank lines
are skipped, a trailing `\r` is removed so CRLF files work, and patterns from
files are OR-ed with `-e` patterns in this order: all `-e` patterns first, then
each file in option order. All CLI flags apply to file patterns too. An empty
pattern file alone is an error; a missing file exits `2` with `Why:`/`Fix:`.

```bash
sieve -f patterns.txt -i logs/*.log
sieve -e 'fatal' -f patterns/extra.txt -f patterns/legacy.txt app.log
```

`-o` prints one line per match rather than per matching source line, which is
useful for extracting fields (`sieve -o '\d{4}-\d{2}-\d{2}' app.log`). It works
with `-e`, `-f`, `-U` and line numbers, and cannot be combined with `-v`, `-c`,
`-l`, `-q`, `--color`, `--json` or context flags.

`--stats` replaces match output with four fixed lines, useful in scripts and
reports:

```
sources searched: 2
sources with matches: 1
matching lines: 2
matches: 3
```

`matches` counts every non-overlapping match across all patterns; `matching
lines` counts distinct lines containing a match (with `-U`, distinct lines of
the whole source); a piped stdin counts as one source. `--stats` cannot be
combined with other output modes.

`--max-count N` limits reported results **per source**: matching lines in
normal text and count modes, matches in `-o`, `-U` and `--json` modes, and
printed lines in `-v` mode. The budget resets for each file (stdin counts as
one source). `N` must be at least 1; `--max-count` cannot be combined with
`--stats`.

`-L` prints the names of sources with **no** matches, one per line (stdin is
reported as `(standard input)`). Exit status is `0` when at least one source was
listed and `1` when every source matched. It works with `-U` and cannot be
combined with other output modes or limits.

Colour is off by default. `--color always` (or the bare `--color`) always emits
ANSI codes, `--color never` never does, and `--color auto` emits them only when
stdout is a terminal. The explicit `--color=MODE` form is unambiguous when a
search pattern follows. Colour modes conflict with `--json`, `--stats` and
other non-text output modes.

`-w` wraps every pattern (including each `-e`/`-f` pattern) with `\b`, so
`cat` no longer matches inside `scatter`. It combines with `-F`, `-U` and all
output modes, but not with `-x` (whole-line matching).

When several sources are searched, path prefixes are shown by default;
`--no-filename` removes them from text, `-o` and count output. Combined with
`--no-line-number` it produces just the matched text, which is convenient for
pipelines. It cannot be combined with `--json`, `-l` or `-L`, which report names
by definition.

`-0` replaces the newline after every output record with a NUL byte, including
text, `-o`, `-l`, `-L`, `-c`, `--json` and `--stats` records. This makes output
safe for `xargs -0` and filenames with whitespace. Context flags (`-A`, `-B`,
`-C`) are rejected because a context block has no unambiguous NUL form.

```bash
sieve -0 -l 'TODO' src/ | xargs -0 -r editor
```

`--max-filesize` applies only to files found while walking a directory. Sizes
accept plain bytes or a `K`, `M` or `G` suffix (optionally followed by `B`), so
`--max-filesize 2M` skips files over 2 MiB. Files named explicitly on the
command line are always searched. Hidden entries and binary files are still
skipped as before.

**Exit codes:** `0` match found, `1` no match, `2` error (bad pattern or I/O).
Errors include a `Why:` and a `Fix:` line.

### Machine-readable output

`--json` emits one object per matching line with a stable set of keys, so the
stream can be piped into `jq` or any other local tool without special cases:

```json
{"path":null,"line":1,"text":"mail ada@example.com","match":"ada@example.com","start":5,"end":20,"groups":["ada@example.com","ada","example.com"]}
```

`path` is `null` for stdin. `start`/`end` are byte offsets into `text` and
`groups` contains one entry per capturing group (group 0 first; `null` when a
group did not participate). With `-v`, the match fields are `null`. `--json`
cannot be combined with `-c`, `-l`, `-q`, `--color` or context flags.

### Searching across lines

`\A` and `\z` are absolute anchors: they match only at the very start and very
end of the searched buffer, even when `-m`/`(?m)` is active. This matters with
`-U`, where `^`/`$` can match at any line boundary but `\A`/`\z` cannot. A
trailing newline therefore prevents `\z` from matching.

By default Sieve searches one line at a time. `-U` (`--multiline-search`)
searches each source as a single buffer, so `\n`, `-s` and patterns spanning
lines work:

```bash
sieve -U 'BEGIN\n.*\nEND' config.txt
sieve -U -s 'fn .*?\{' src/
```

`-U` text output prefixes the starting line number; `-U --json` adds `column`
(byte column within the line) and `end_line` to the stable key set, and `text`
holds the whole matched span rather than a single source line. `-U` cannot be
combined with `-v`, `-x`, `-c`, `-l`, `-q`, `--color` or context flags.

### Examples

```bash
sieve -n 'error|warn' logs/app.log            # search one file
sieve -i -l 'TODO' src/                       # files containing TODO
sieve -c '^\s*fn ' src/*.rs                   # per-file counts
sieve -C 2 'panic' output.txt                 # two lines of context
git status --short | sieve -F '?? '           # fixed-string search on a pipe
sieve --json '(\w+)@(\w+\.\w+)' contacts.txt | jq -r '.groups[0]'
sieve -U 'error:.*\n\s+at ' crash.log                 # match across two lines
sieve -U -m '\ABEGIN' config.txt                      # buffer start, not line start
sieve -e 'error' -e 'panic' -e 'FATAL' app.log        # three patterns, OR-ed
sieve -o '(\w+)@\w+\.\w+' contacts.txt                # extract one match per line
sieve --stats -e 'TODO' -e 'FIXME' src/                # aggregate report
sieve -o --max-count 3 '\b[A-Z]{2,}\b' app.log         # first three matches only
sieve -L 'error' logs/*.log                           # clean log files only
sieve --color=always 'error' app.log | less -R         # keep colour through a pipe
sieve -w 'TODO' src/                                   # whole-word TODO only
sieve --no-filename -o --no-line-number 'error' logs/  # just the matched text
sieve -0 -l 'TODO' src/ | xargs -0 -r rm             # safe filename pipeline
sieve -l 'error' --max-filesize 2M logs/             # ignore huge log files
echo 'mail ada@example.com' | sieve '(\w+)@(\w+\.\w+)'  # captures via the library
```

## Library

```rust
use sieve::Regex;

let re = Regex::new(r"(\w+)@(\w+\.\w+)").unwrap();
let text = "mail me at ada@example.com";
let m = re.find(text).unwrap();
assert_eq!(m.as_str(text), "ada@example.com");
assert_eq!(m.group(1, text), Some("ada"));
assert_eq!(re.group_count(), 3); // group 0 is the whole match
```

Public surface: `Regex::{new, with_flags, find, find_from, find_iter,
captures, is_match, debug_program, group_count}`, `Match`, `FindIter`, and the
`ast`, `parser`, `compile`, `program`, `matcher` modules for inspection.

`find_iter` follows backtracking-iterator semantics: after reporting an empty
match it retries the same position for a non-empty one before advancing, so a
lazy pattern like `b*?\w*?` yields both the empty match and the longer match at
that position.

A runnable tour of the whole API lives in `examples/basic.rs`:

```bash
cargo run --example basic
```

It demonstrates captures, iteration, flags, UTF-8 byte offsets, the debug
program listing and parse errors. The library docs also contain two doctests
covered by `cargo test`.

## Architecture

```
pattern text
   │
   ▼
parser.rs    recursive descent → ast.rs (Ast, CharClass, Flags)
   │
   ▼
compile.rs   Thompson construction → program.rs (Inst, Assert, Program)
   │
   ▼
matcher.rs   Pike VM with capture slots → Match (byte offsets)
   │
   ├── lib.rs    reusable library API
   └── main.rs   ripgrep-like CLI
```

The VM de-duplicates threads by program counter and attaches to each thread the
sequence of `Split` branches it took (`0` = preferred, `1` = alternative).
Comparing these paths lexicographically, after the starting position, is
exactly leftmost-first preference: `a+` prefers the path that loops twice over
the path that exits early, so it returns `aaa` from `xxaaay`, while `a+?`
prefers the early exit. A match is returned only once no still-runnable thread
has a better `(start, path)`; that is what keeps greedy and lazy quantifiers
correct without backtracking. Thread-visit stamps are reusable buffers with a
generation counter, so a long search does not allocate twice per character.

## 📦 What's Inside

```text
sieve/
├── .gitattributes            <- LF line endings on every platform
├── assets/                   <- locally generated logo and social preview
├── .gitignore                <- transient AIKit state and target/ excluded
├── Cargo.lock                <- pinned dependency graph (only this crate)
├── Cargo.toml                <- zero dependencies, lib + bin
├── README.md                 <- this file
├── rust-toolchain.toml       <- pinned GNU toolchain for this host
├── src/
│   ├── lib.rs                <- public API and docs
│   ├── main.rs               <- CLI
│   ├── ast.rs                <- AST, character classes, flags
│   ├── parser.rs             <- recursive-descent parser
│   ├── compile.rs            <- Thompson construction
│   ├── program.rs            <- NFA instructions
│   └── matcher.rs            <- Pike VM
├── examples/
│   └── basic.rs              <- runnable library tour (`cargo run --example basic`)
├── tests/
│   ├── cli.rs                <- end-to-end binary tests
│   └── regressions.rs        <- leftmost-first cases found by differential review
├── inventory.py              <- AI-compat inventory
├── demo.py                   <- AI-compat scripted drive
├── LICENSE                   <- Aegean License 1.1 (AL-1.1): free personal use
├── COMMERCIAL.md             <- commercial licensing terms
├── LICENSES/                 <- REUSE licence texts
├── REUSE.toml                <- machine-readable SPDX metadata
└── .aikit/                   <- this project's memory: record, ledger, decisions
```

## Verification

`cargo test` runs unit tests next to every module, CLI integration tests, and
the doctest. The suite includes:

- greedy vs lazy quantifiers, counted repeats, alternation priority,
  captures, anchors, word boundaries, UTF-8 byte offsets, empty matches;
- CLI exit codes, count / invert / fixed-string / directory modes;
- a pathological `(a+)+$` input that must finish in bounded time;
- regression cases found by differential review against Python's `re` under
  `re.ASCII` (783 randomized patterns/inputs across two fuzz passes, all
  agreeing on the leftmost match), covering counted repeats, alternation
  priority, nested quantifiers, Unicode byte offsets and ASCII word boundaries.

<!-- aegean:brand-assets:start -->
## 🎨 Brand Assets

> **Locally generated brand assets.** The banner and logo are deterministic fallback artwork; no image model or network was used. Unlike AI-generated brand assets, they are reproducible SVG output, and they are illustrative rather than literal depictions of every feature or the full project scope.
<!-- aegean:brand-assets:end -->

## 📜 License

Free for personal use under the Aegean License 1.1 (AL-1.1); see [LICENSE](LICENSE). Any commercial use needs the Aegean Commercial License 1.0 (ACL-1.0); see [COMMERCIAL.md](COMMERCIAL.md).
