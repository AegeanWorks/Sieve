#!/usr/bin/env python3
"""Headless scripted drive for Sieve.

Runs a fixed set of searches through the built binary (or through a deterministic
in-process fallback when the binary has not been built yet) and prints
WORLD-DELTA lines. No input, no network, exits 0.
"""
from __future__ import annotations

import os
import subprocess
import sys
from pathlib import Path

CASES = [
    ("error|warn", "ok\nerror: disk\nwarn: low\n"),
    (r"\b\w+@\w+\.\w+\b", "mail ada@example.com now\n"),
    (r"a(b|c)+?", "xxabcbcyy\n"),
]


def binary() -> Path | None:
    name = "sieve.exe" if os.name == "nt" else "sieve"
    candidate = Path(__file__).resolve().parent / "target" / "debug" / name
    return candidate if candidate.is_file() else None


def run_binary(exe: Path, pattern: str, text: str) -> str:
    result = subprocess.run(
        [str(exe), "-n", pattern],
        input=text,
        text=True,
        encoding="utf-8",
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        timeout=10,
        check=False,
    )
    if result.returncode not in (0, 1):
        raise RuntimeError(result.stderr.strip() or "sieve failed")
    return result.stdout


def fallback(pattern: str, text: str) -> str:
    """A deliberately tiny, deterministic stand-in used before `cargo build`."""
    hits = [line for line in text.splitlines() if pattern.split("|")[0] in line]
    return "".join(f"{index + 1}:{line}\n" for index, line in enumerate(hits))


def main() -> int:
    if "--scripted" not in sys.argv:
        print("Usage: python demo.py --scripted")
        return 2

    exe = binary()
    print(f"MODE: {'binary' if exe else 'fallback'}")
    total = 0
    for pattern, text in CASES:
        out = run_binary(exe, pattern, text) if exe else fallback(pattern, text)
        count = len(out.splitlines())
        total += count
        print(f"WORLD-DELTA: {pattern} -> {count} line(s)")
    print(f"WORLD-DELTA: total={total}")
    print("OK: scripted drive complete")
    return 0


if __name__ == "__main__":
    sys.exit(main())
