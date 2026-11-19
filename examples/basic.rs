//! A short tour of the Sieve library API.
//!
//! Run it from the project root with:
//!
//! ```bash
//! cargo run --example basic
//! ```

use sieve::ast::Flags;
use sieve::Regex;

fn main() {
    let text = "Contact ada@example.com or grace@lovelace.org for help.\n";

    // 1. Compile a pattern and find the leftmost match.
    let email = Regex::new(r"(\w+)@(\w+\.\w+)").expect("valid pattern");
    if let Some(m) = email.find(text) {
        println!("first email: {}", m.as_str(text));
        println!("  user:   {:?}", m.group(1, text));
        println!("  domain: {:?}", m.group(2, text));
        println!("  bytes:  {}..{}", m.start, m.end);
        // Group 0 is the whole match, followed by the two parenthesised groups.
        assert_eq!(email.group_count(), 3);
    }

    // 2. Iterate over every non-overlapping match.
    let all: Vec<&str> = email.find_iter(text).map(|m| m.as_str(text)).collect();
    println!("all emails: {all:?}");

    // 3. Initial flags combine with inline scoped flags.
    let flags = Flags {
        ignore_case: true,
        ..Flags::default()
    };
    let log_pattern = Regex::with_flags(r"(?i:error)|warn", flags).expect("valid pattern");
    let log = "ERROR: disk full\nwarning: low memory\n";
    assert!(log_pattern.is_match(log));
    let found: Vec<&str> = log_pattern.find_iter(log).map(|m| m.as_str(log)).collect();
    println!("log hits: {found:?}");

    // 4. Match spans are byte offsets, so they slice UTF-8 safely.
    let accented = Regex::new("é+").expect("valid pattern");
    let m = accented.find("xééy").expect("a match");
    println!("accented: {:?} at {}..{}", m.as_str("xééy"), m.start, m.end);

    // 5. The compiled NFA is inspectable without any external tool.
    let compiled = Regex::new("a(b|c)+?").expect("valid pattern");
    let listing = compiled.debug_program();
    println!("\nfirst three instructions of a(b|c)+?:");
    for line in listing.lines().take(3) {
        println!("{line}");
    }

    // 6. Parse errors report a one-based column.
    if let Err(err) = Regex::new("(unclosed") {
        println!("\nexpected parse error: {err}");
    }
}
