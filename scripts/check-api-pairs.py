#!/usr/bin/env python3
"""Check whether each before-and-after pair breaks its consumer, by its compiler.

`crates/beholder/tests/fixtures/api-pairs.toml` states `breaks` for each pair, and the
Rust tests hold the library's verdicts to it. This script compiles the consumer against
both sides, or runs it for Python, and fails on a pair whose `breaks` the compiler
contradicts, whose consumer does not compile before the change, or whose library does
not compile on its own.

Needs `rustc`, `go`, `tsc` and `python3` for the languages it checks.
"""

import argparse
import concurrent.futures
import os
import pathlib
import subprocess
import sys
import tempfile
import tomllib

FIXTURE = (
    pathlib.Path(__file__).resolve().parent.parent
    / "crates/beholder/tests/fixtures/api-pairs.toml"
)

# What the `same-name-other-type` pair imports.
TYPESCRIPT_FILES = {
    "a.ts": "export interface Thing { a: string }\n",
    "b.ts": "export interface Thing { b: number }\n",
    "package.json": '{"type": "module"}',
}

RUSTC = ["rustc", "--edition", "2024", "--emit", "metadata", "-A", "warnings"]


def layout(language, library, consumer):
    """The files of a project, the command that builds the library, and the one that
    builds the consumer."""
    if language == "rust":
        return {"lib.rs": library, "main.rs": consumer}, [
            [*RUSTC, "--crate-type", "lib", "--crate-name", "lib", "lib.rs"],
            [*RUSTC, "--extern", "lib=liblib.rmeta", "main.rs"],
        ]
    if language == "go":
        return {
            "lib/lib.go": library,
            "main.go": consumer,
            "go.mod": "module m\n\ngo 1.21\n",
        }, [["go", "vet", "-unreachable", "./lib"], ["go", "vet", "-unreachable", "."]]
    if language == "typescript":
        options = "--noEmit --strict --target es2022 --module nodenext".split()
        return {"lib.ts": library, "main.ts": consumer, **TYPESCRIPT_FILES}, [
            ["tsc", *options, "lib.ts"],
            ["tsc", *options, "main.ts"],
        ]
    return {"lib.py": library, "main.py": consumer}, [
        ["python3", "-c", "import lib"],
        ["python3", "main.py"],
    ]


def build(language, library, consumer):
    """What does not build, `library` or `consumer`, and what the compiler printed."""
    files, commands = layout(language, library, consumer)
    with tempfile.TemporaryDirectory() as directory:
        for name, text in files.items():
            path = pathlib.Path(directory, name)
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(text)
        for part, command in zip(("library", "consumer"), commands):
            done = subprocess.run(
                command, cwd=directory, capture_output=True, text=True, timeout=300
            )
            if done.returncode != 0:
                return part, done.stdout + done.stderr
    return None, ""


def check(pair):
    """The complaint about a pair, or None."""
    name = f"{pair['language']}:{pair['id']}"
    failed, output = build(pair["language"], pair["before"], pair["consumer"])
    if failed:
        return f"{name}: the {failed} does not build before the change\n{output}"
    failed, output = build(pair["language"], pair["after"], pair["consumer"])
    if failed == "library":
        return f"{name}: the library does not build after the change\n{output}"
    if (failed == "consumer") != pair["breaks"]:
        return f"{name}: breaks = {str(pair['breaks']).lower()} is wrong\n{output}"
    return None


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--language", action="append", help="only pairs of a language")
    parser.add_argument("--fixture", type=pathlib.Path, default=FIXTURE)
    parser.add_argument("--jobs", type=int, default=min(4, os.cpu_count() or 1))
    options = parser.parse_args()

    pairs = tomllib.loads(options.fixture.read_text())["pair"]
    if options.language:
        pairs = [pair for pair in pairs if pair["language"] in options.language]
    with concurrent.futures.ThreadPoolExecutor(options.jobs) as pool:
        complaints = [complaint for complaint in pool.map(check, pairs) if complaint]
    for complaint in complaints:
        print(complaint, file=sys.stderr)
    print(f"{len(pairs)} pairs, {len(complaints)} wrong")
    return 1 if complaints or not pairs else 0


if __name__ == "__main__":
    sys.exit(main())
