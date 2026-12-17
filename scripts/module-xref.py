#!/usr/bin/env python3
# Copyright (C) 2026 Daniel Kurdoghlian
# Pushing Pixels, Vienna <https://pushingpixels.at>
# SPDX-License-Identifier: GPL-3.0-or-later
"""Count cross-references between the top-level modules of `src/` and report cycles.

Read-only counter of PLAN-phase-1-core-split.md, appendix A (table 1.3). It walks
`src/**/*.rs`, strips `//` comments, maps each file to its top-level module and counts
`crate::<module>` and `dictate::<module>` paths, including `use crate::{a, b::c}` groups.
`#[path]` inclusions are not followed (see S5 of the plan).

Usage:
  scripts/module-xref.py            print the edge table, every cycle and every finding
  scripts/module-xref.py --check    also exit 1 on any finding (step `xref` of scripts/check.sh)

Findings (block 2 acceptance): a module cycle; a path `palette` <-> `diagnose` or tool -> `daemon`; `&Config` in
`stream`, `filter`, `gain` or `src/engine` (tests included); `env::var` in `engine`, `stream`, `filter`, `gain` or
`preroll`.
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
NO_CONFIG = ["stream.rs", "filter.rs", "gain.rs", "engine"]
NO_ENV = ["engine", "stream.rs", "filter.rs", "gain.rs", "preroll.rs"]
CONFIG_PAT = re.compile(r"&\s*(?:crate::config::|dictate::config::)?Config\b")
ENV_PAT = re.compile(r"\benv::var(?:_os)?\s*\(")


def files_of(names: list[str]) -> list[Path]:
    out = []
    for name in names:
        path = SRC / name
        out.extend(sorted(path.rglob("*.rs")) if path.is_dir() else [path])
    return out


def pattern_hits(names: list[str], pat: re.Pattern) -> list[str]:
    hits = []
    for path in files_of(names):
        for no, line in enumerate(strip_comments(path.read_text(encoding="utf-8")).splitlines(), 1):
            if pat.search(line):
                hits.append(f"{path.relative_to(ROOT)}:{no}")
    return hits


def top_module(path: Path) -> str:
    rel = path.relative_to(SRC)
    if rel.parts[0] == "bin":
        # src/bin/dictate-ui/... and src/bin/dictate-settings.rs count as their binary.
        name = rel.parts[1]
        return "bin/" + (name[:-3] if name.endswith(".rs") else name)
    name = rel.parts[0]
    return name[:-3] if name.endswith(".rs") else name


def strip_comments(text: str) -> str:
    out = []
    for line in text.splitlines():
        # Drop `//` comments (incl. doc comments); string literals with `//` are rare enough here.
        idx = line.find("//")
        out.append(line if idx < 0 else line[:idx])
    return "\n".join(out)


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
    pat = re.compile(r"\b(?:crate|dictate)::(\{|[a-z_][a-z0-9_]*)")
    for path in sorted(SRC.rglob("*.rs")):
        src_mod = top_module(path)
        text = strip_comments(path.read_text(encoding="utf-8"))
        for m in pat.finditer(text):
            if m.group(1) == "{":
                end = matching_brace(text, m.start(1))
                targets = group_heads(text[m.start(1) + 1 : end])
            else:
                targets = [m.group(1)]
            for t in targets:
                if t in modules and t != src_mod:
                    edges[src_mod][t] += 1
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
        print(f"&Config in a core module: {hit}")
    for hit in env_hits:
        print(f"env::var in a core module: {hit}")
    if not config_hits and not env_hits:
        print("core modules: no &Config, no env::var")
    return 1 if check and (sccs or bad or config_hits or env_hits) else 0


if __name__ == "__main__":
    sys.exit(main())
