#!/usr/bin/env python3
# Copyright (C) 2026 Daniel Kurdoghlian
# Pushing Pixels, Vienna <https://pushingpixels.at>
# SPDX-License-Identifier: GPL-3.0-or-later
"""Count cross-references between the top-level modules of `src/` and report cycles.

Read-only counter of PLAN-phase-1-core-split.md, appendix A (table 1.3). It walks
`src/**/*.rs`, strips comments (a `//` inside a string literal stays), maps each file to its top-level module and
counts `crate::<module>` and `dictate::<module>` paths, including `use crate::{a, b::c}` groups. A `super::` chain
that climbs to the crate root counts like a `crate::` path (the file's module depth plus the enclosing inline
`mod x {` blocks decide where it ends), and so does a name that `src/lib.rs` re-exports (`pub use audio::pulse_capture`
makes `crate::pulse_capture` an edge to `audio`). `#[path]` inclusions are not followed (see S5 of the plan).

Usage:
  scripts/module-xref.py            print the edge table, every cycle and every finding
  scripts/module-xref.py --check    also exit 1 on any finding (step `xref` of scripts/check.sh)

Findings (block 2 acceptance): a module cycle; a path `palette` <-> `diagnose` or tool -> `daemon`; `&Config` in
`stream`, `filter`, `gain` or `src/engine` (tests included; `&mut Config`, `Config` by value and `Arc<Config>` count
as well); `env::var`, `env::vars` and imports of them in `engine`, `stream`, `filter`, `gain` or `preroll`. Both
rules also cover the crates `dictate-core` (`crates/dictate-core/src`, since block 4), `dictate-engines`
(`crates/dictate-engines/src`) and `dictate-finish` (`crates/dictate-finish/src`, both since block 5), where that code
lives.
"""

import re
import sys
from collections import defaultdict
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SRC = ROOT / "src"
TOOLS = ("palette", "diagnose", "actions")
FORBIDDEN = [("palette", "diagnose"), ("diagnose", "palette")] + [(t, "daemon") for t in TOOLS]
# Core candidates take option structs, not the configuration, and read no environment (the binaries pass values in).
# Since block 4 the code of `stream`, `filter` and `gain` lives in the crate `dictate-core` (`src/` keeps thin
# re-exports); a name with a `/` is a path from the repository root and is checked as well.
CORE_CRATE = "crates/dictate-core/src"
ENGINES_CRATE = "crates/dictate-engines/src"
FINISH_CRATE = "crates/dictate-finish/src"
NO_CONFIG = ["stream.rs", "filter.rs", "gain.rs", "engine", CORE_CRATE, ENGINES_CRATE, FINISH_CRATE]
NO_ENV = ["engine", "stream.rs", "filter.rs", "gain.rs", "preroll.rs", CORE_CRATE, ENGINES_CRATE, FINISH_CRATE]
# The rule is "no configuration in a core module": the type in any position (`&Config`, `&mut Config`, by value,
# `Arc<Config>`). Constants of `config` (`MAX_GAIN_DB_LIMIT`) are not the type. One use is allowed: the filter test
# takes the default blocklist from `Config::default().blocklist` (no value of a configuration is passed on).
CONFIG_PAT = re.compile(r"\bConfig\b(?!::default\(\)\.blocklist\b)")
# Any read of the environment, also through an import (`use std::env::var as getenv`, `use std::env::{vars, var}`).
ENV_FUNCS = r"(?:var|vars|var_os|vars_os)"
ENV_PAT = re.compile(rf"\benv::{ENV_FUNCS}\b|\buse\s+(?:std::)?env::\{{[^}}]*\b{ENV_FUNCS}\b")


def files_of(names: list[str]) -> list[Path]:
    out = []
    for name in names:
        path = ROOT / name if "/" in name else SRC / name
        out.extend(sorted(path.rglob("*.rs")) if path.is_dir() else [path])
    return out


def line_of(text: str, offset: int) -> int:
    return text.count("\n", 0, offset) + 1


def pattern_hits(names: list[str], pat: re.Pattern) -> list[str]:
    hits = []
    for path in files_of(names):
        text = strip_comments(path.read_text(encoding="utf-8"))
        for m in pat.finditer(text):
            hits.append(f"{path.relative_to(ROOT)}:{line_of(text, m.start())}")
    return hits


def top_module(path: Path) -> str:
    rel = path.relative_to(SRC)
    if rel.parts[0] == "bin":
        # src/bin/dictate-ui/... and src/bin/dictate-settings.rs count as their binary.
        name = rel.parts[1]
        return "bin/" + (name[:-3] if name.endswith(".rs") else name)
    name = rel.parts[0]
    return name[:-3] if name.endswith(".rs") else name


CHAR_LITERAL = re.compile(r"'(?:\\(?:x[0-9a-fA-F]{2}|u\{[0-9a-fA-F_]+\}|.)|[^'\\])'")
RAW_STRING_START = re.compile(r'b?r(#*)"')


def lex(text: str, blank_strings: bool) -> str:
    """The text without comments (line and nested block comments, doc comments included). Newlines stay, so offsets
    map to the same line numbers. A `//` inside a string, raw string or char literal does not start a comment. With
    `blank_strings` the content of string and char literals is replaced by spaces (for brace counting)."""
    out: list[str] = []
    i, n = 0, len(text)

    def literal(chunk: str) -> str:
        return "".join(c if c == "\n" else " " for c in chunk) if blank_strings else chunk

    while i < n:
        c = text[i]
        two = text[i : i + 2]
        if two == "//":
            while i < n and text[i] != "\n":
                i += 1
        elif two == "/*":
            depth = 0
            while i < n:
                if text[i : i + 2] == "/*":
                    depth += 1
                    i += 2
                elif text[i : i + 2] == "*/":
                    depth -= 1
                    i += 2
                    if depth == 0:
                        break
                else:
                    if text[i] == "\n":
                        out.append("\n")
                    i += 1
        elif c == '"':
            j = i + 1
            while j < n and text[j] != '"':
                j += 2 if text[j] == "\\" else 1
            out.append('"' + literal(text[i + 1 : j]) + '"')
            i = j + 1
        elif (c == "r" or c == "b") and (i == 0 or not (text[i - 1].isalnum() or text[i - 1] == "_")) and (
            m := RAW_STRING_START.match(text, i)
        ):
            end = text.find('"' + m.group(1), m.end())
            end = n if end < 0 else end
            out.append(text[i : m.end()] + literal(text[m.end() : end]) + text[end : end + 1 + len(m.group(1))])
            i = end + 1 + len(m.group(1))
        elif c == "'" and (m := CHAR_LITERAL.match(text, i)):
            out.append("'" + literal(m.group(0)[1:-1]) + "'")
            i = m.end()
        else:
            out.append(c)
            i += 1
    return "".join(out)


def strip_comments(text: str) -> str:
    return lex(text, blank_strings=False)


def inline_mod_spans(text: str) -> list[tuple[int, int]]:
    """Spans of the inline `mod name { ... }` blocks of a file (offsets into the comment-free text)."""
    code = lex(text, blank_strings=True)
    spans, stack = [], []
    mod_open = re.compile(r"\bmod\s+[A-Za-z_][A-Za-z0-9_]*\s*\{")
    opens = {m.end() - 1 for m in mod_open.finditer(code)}
    for i, ch in enumerate(code):
        if ch == "{":
            stack.append((i, i in opens))
        elif ch == "}" and stack:
            start, is_mod = stack.pop()
            if is_mod:
                spans.append((start, i))
    return spans


def module_path(path: Path) -> list[str]:
    """Module path of a file below `src/` (`src/palette/intent.rs` is `palette::intent`); empty for the crate root."""
    parts = list(path.relative_to(SRC).parts)
    parts[-1] = parts[-1][:-3]
    if parts[-1] in ("mod", "lib", "main"):
        parts.pop()
    return parts


def root_reexports(modules: set[str]) -> dict[str, str]:
    """Names that `src/lib.rs` re-exports from a top-level module (`pub use audio::pulse_capture;`), mapped to it."""
    text = strip_comments((SRC / "lib.rs").read_text(encoding="utf-8"))
    aliases = {}
    for m in re.finditer(r"^\s*pub\s+use\s+([a-z_][a-z0-9_]*)::([a-z_][a-z0-9_]*)(?:\s+as\s+([a-z_][a-z0-9_]*))?\s*;", text, re.M):
        if m.group(1) in modules:
            aliases[m.group(3) or m.group(2)] = m.group(1)
    return aliases


def group_heads(body: str) -> list[str]:
    """Top-level names inside a `{...}` use group, ignoring nested groups."""
    heads, depth, cur = [], 0, ""
    for ch in body:
        if ch == "{":
            depth += 1
        elif ch == "}":
            depth -= 1
        elif ch == "," and depth == 0:
            heads.append(cur)
            cur = ""
            continue
        if depth == 0 and ch not in "{}":
            cur += ch
    heads.append(cur)
    names = []
    for h in heads:
        m = re.match(r"\s*([A-Za-z_][A-Za-z0-9_]*)", h)
        if m:
            names.append(m.group(1))
    return names


def matching_brace(text: str, start: int) -> int:
    depth = 0
    for i in range(start, len(text)):
        if text[i] == "{":
            depth += 1
        elif text[i] == "}":
            depth -= 1
            if depth == 0:
                return i
    return len(text)


def count_edges(modules: set[str]) -> dict[str, dict[str, int]]:
    edges: dict[str, dict[str, int]] = defaultdict(lambda: defaultdict(int))
    aliases = root_reexports(modules)
    pat = re.compile(r"(?<![\w:])(?:(?:crate|dictate)::|((?:super::)+))(\{|[a-z_][a-z0-9_]*)")

    def add(src_mod: str, target: str) -> None:
        target = aliases.get(target, target)
        if target in modules and target != src_mod:
            edges[src_mod][target] += 1

    for path in sorted(SRC.rglob("*.rs")):
        src_mod = top_module(path)
        text = strip_comments(path.read_text(encoding="utf-8"))
        mods = inline_mod_spans(path.read_text(encoding="utf-8"))
        here = module_path(path)
        for m in pat.finditer(text):
            if m.group(1):
                # `super::` chain: where does it end? Inline `mod x {` blocks add one level each. Binaries have their
                # own crate root, so only paths inside the library are resolved.
                if src_mod.startswith("bin/"):
                    continue
                nested = sum(1 for a, b in mods if a < m.start() < b)
                if len(here) + nested - m.group(1).count("super::") != 0:
                    continue
            if m.group(2) == "{":
                end = matching_brace(text, m.start(2))
                targets = group_heads(text[m.start(2) + 1 : end])
            else:
                targets = [m.group(2)]
            for t in targets:
                add(src_mod, t)
    return edges


def find_cycles(edges: dict[str, dict[str, int]]) -> list[list[str]]:
    """Strongly connected components with more than one module (Tarjan)."""
    index, low, stack, on, sccs = {}, {}, [], set(), []
    counter = [0]

    def visit(v: str) -> None:
        index[v] = low[v] = counter[0]
        counter[0] += 1
        stack.append(v)
        on.add(v)
        for w in edges.get(v, {}):
            if w not in index:
                visit(w)
                low[v] = min(low[v], low[w])
            elif w in on:
                low[v] = min(low[v], index[w])
        if low[v] == index[v]:
            comp = []
            while True:
                w = stack.pop()
                on.discard(w)
                comp.append(w)
                if w == v:
                    break
            if len(comp) > 1:
                sccs.append(sorted(comp))

    for v in sorted(edges):
        if v not in index:
            visit(v)
    return sccs


def main() -> int:
    check = "--check" in sys.argv[1:]
    modules = {p.stem if p.is_file() else p.name for p in SRC.iterdir() if p.name != "bin"}
    modules.discard("lib")
    modules.discard("main")
    edges = count_edges(modules)
    for src_mod in sorted(edges):
        row = sorted(edges[src_mod].items(), key=lambda kv: (-kv[1], kv[0]))
        print(f"{src_mod:22} " + ", ".join(f"{t} {n}" for t, n in row))
    sccs = find_cycles(edges)
    print()
    for comp in sccs:
        pairs = [
            f"{a} -> {b} {edges[a][b]}" for a in comp for b in comp if a != b and edges.get(a, {}).get(b)
        ]
        print("cycle: " + " | ".join(pairs))
    if not sccs:
        print("cycles: none")
    bad = [(a, b, edges[a][b]) for a, b in FORBIDDEN if edges.get(a, {}).get(b)]
    for a, b, n in bad:
        print(f"forbidden: {a} -> {b} {n}")
    if not bad:
        print("forbidden paths: none")
    config_hits = pattern_hits(NO_CONFIG, CONFIG_PAT)
    env_hits = pattern_hits(NO_ENV, ENV_PAT)
    for hit in config_hits:
        print(f"Config in a core module: {hit}")
    for hit in env_hits:
        print(f"environment read in a core module: {hit}")
    if not config_hits and not env_hits:
        print("core modules: no Config, no environment read")
    return 1 if check and (sccs or bad or config_hits or env_hits) else 0


if __name__ == "__main__":
    sys.exit(main())
