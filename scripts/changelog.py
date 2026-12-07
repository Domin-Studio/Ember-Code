#!/usr/bin/env python3
"""Changelog fragments: one file per change in changelog.d/, so pull requests
never conflict over CHANGELOG.md.

  python3 scripts/changelog.py check      # every fragment is well formed (CI runs this)
  python3 scripts/changelog.py assemble   # move all fragments into CHANGELOG.md's
                                          # "## [Unreleased]" section, then delete them

A fragment is a Markdown file such as changelog.d/api-chat.md:

    ### Added
    - **API chat**: chat with ...

Its headings must be Keep a Changelog sections (Added, Changed, Deprecated,
Removed, Fixed, Security); every line below a heading is part of that section.
"""
import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
FRAGMENTS = ROOT / "changelog.d"
CHANGELOG = ROOT / "CHANGELOG.md"
SECTIONS = ["Added", "Changed", "Deprecated", "Removed", "Fixed", "Security"]


def parse(text, name):
    """{section: [lines]} of a fragment, or raises ValueError naming the problem."""
    out = {}
    current = None
    for n, line in enumerate(text.splitlines(), 1):
        heading = re.fullmatch(r"### (\w+)\s*", line)
        if heading:
            current = heading.group(1)
            if current not in SECTIONS:
                raise ValueError(f"{name}:{n}: unknown section '{current}' (use {', '.join(SECTIONS)})")
            out.setdefault(current, [])
        elif line.strip():
            if current is None:
                raise ValueError(f"{name}:{n}: text before the first '### <Section>' heading")
            out[current].append(line)
    if not any(out.values()):
        raise ValueError(f"{name}: no entries")
    return out


def fragments():
    return sorted(p for p in FRAGMENTS.glob("*.md") if p.name != "README.md")


def check():
    problems = []
    for p in fragments():
        try:
            parse(p.read_text(encoding="utf-8"), p.name)
        except ValueError as e:
            problems.append(str(e))
    for problem in problems:
        print(f"error: {problem}", file=sys.stderr)
    return 1 if problems else 0


def assemble():
    if check():
        return 1
    files = fragments()
    if not files:
        print("no fragments")
        return 0
    text = CHANGELOG.read_text(encoding="utf-8")
    start = text.index("## [Unreleased]\n") + len("## [Unreleased]\n")
    end_match = re.search(r"^## \[", text[start:], re.M)
    end = start + end_match.start() if end_match else len(text)
    # The Unreleased section as {section: [lines]}, keeping its order.
    unreleased = parse(text[start:end], "CHANGELOG.md") if text[start:end].strip() else {}
    for p in files:
        for section, lines in parse(p.read_text(encoding="utf-8"), p.name).items():
            unreleased.setdefault(section, []).extend(lines)
    body = ""
    for section in SECTIONS:
        if unreleased.get(section):
            body += f"### {section}\n" + "\n".join(unreleased[section]) + "\n"
    if end_match:
        body += "\n"
    CHANGELOG.write_text(text[:start] + body + text[end:], encoding="utf-8", newline="\n")
    for p in files:
        p.unlink()
    print(f"moved {len(files)} fragments into CHANGELOG.md")
    return 0


if __name__ == "__main__":
    command = sys.argv[1] if len(sys.argv) > 1 else ""
    if command == "check":
        sys.exit(check())
    if command == "assemble":
        sys.exit(assemble())
    print(__doc__)
    sys.exit(2)
