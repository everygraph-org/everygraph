#!/usr/bin/env python3
"""Check the drift that the repository sweeps find most often (standard library only).

Checks:
  1. Code under crates/, tools/ and bench/ names no closed issue: a `TODO(#N)` tag, a #N
     in a string literal or an `issues/N` link fails when N is closed and the same line
     names no other issue: with --github, no open one. Closed issues are those that
     --closes names ("Closes #N" in a pull request) and, with --github, those GitHub lists
     as closed. A `reference` or
     `source` of a benchmark spec says where a number comes from: it may be closed. The
     tests of the tools (tools/test_*) hold made-up numbers.
  2. No file outside the records (lab/, bench/results/, docs/research/) names an issue in
     the old way: a path under the plan's old directory, or a name shaped like the old
     ones (a milestone or a track, two digits). An issue is `#N`;
     docs/research/issue-names.md has the number of each old name. A path of lab/ and a
     path pinned to a commit (`COMMIT:path`) keep their words.
  3. Every Rust file outside lab/ that allows `unsafe_code` says in its module comment
     (`//!`) why safe code is not enough ("Why safe code is not enough" or "Why
     `unsafe`") and which Miri test reaches its `unsafe` code ("Miri test", or why none
     is possible). These files are the list of `unsafe` modules: --unsafe prints it.
  4. Every card id of the review of 2026-12 that a tracked text file or an open issue
     cites names a card: a word shaped like an id (`zheng-2015-flashgraph`: a name, a
     year, a word) is a `## <id>` heading of some
     `docs/research/review-2026-12/*/cards.md`, unless NOT_CARDS lists it; a link
     `cards.md#<id>` names a heading of the file it points to.
  5. No document cites in backticks a repository path or a test that is gone. The
     documents are the tracked Markdown files outside the records and docs/reports/, and
     the open issues. Only inline code spans count: fenced blocks hold commands and
     outputs, and a ticked box (`- [x]`) is a record of what was done.
     - A path is a word of a span made of names joined by `/`, or one file name with a
       known extension (FILE_EXT). A word with a variable, a glob or a placeholder (`$`,
       `*`, `?`, `{`, `<`, `…`, `~`), an absolute path and a URL are not paths; a
       trailing `:LINE`, `#anchor` or `::item` is dropped. Paths under lab/ (history)
       and bench/results/ (old runs) are not checked.
     - A test name is a span that is one snake_case word of four parts or more, the shape
       of this repository's test names, after a `path::` prefix or `()` is dropped.
     - A citation fails only when it is gone: a path that git history deleted or moved
       (renames count as deletions) and that no tracked file or directory outside lab/
       now ends with, under its crate too (`core/src` is `everygraph-core/src`); a test
       name that a removed `fn` or `def` line held and that no code file outside the
       records still names. A path or name that never existed passes: a file that a run
       creates (`results.txt`, `.env.local`), a path of the data root, a file or test
       that an open issue will add. A shallow clone sees less history, so it finds
       less, never more.
  6. No open issue cites a line number of a file in the repository ("l. 85", "lines 3-4",
     "path.rs:447", "#L12"): it goes stale after a refactor, so cite the item (function,
     type, section) instead. Code outside the repository may keep its line numbers.

Without --github the checks read the tree (and --closes) alone, so they fail only on a
change of the tree: they run in every gate, in docs.yml and in the pre-commit hook. What
needs the issues (the closed ones, the text of the open ones) runs with --github, after a
merge (tools/merge.sh). Only the issues that the owner's account wrote are read as text.

Usage: python3 docs/tools/check_drift.py [--root REPO] [--closes TEXT] [--github] [--unsafe]
Exit status 0 when every check passes, 1 otherwise.
"""

import argparse
import pathlib
import posixpath
import re
import subprocess
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[2] / "tools"))
import issues  # noqa: E402

CODE_DIRS = ("crates", "tools", "bench")
CODE_EXT = {".rs", ".py", ".pyi", ".sh", ".toml", ".yml", ".yaml", ".js", ".mjs", ".ts"}
PROVENANCE = re.compile(r'\b(?:reference|source) = "')
OLD_NAME = re.compile(r"(?<![\w.-])(?:(?:\.\.?/)*plan(?=/)[\w./-]*[\w/]"
                      r"|(?:[fm]\d|g|rs|v02|x-(?:an|dyn|proj|scale|ui))-\d\d[a-z]?(?:-[a-z0-9]+)*(?![A-Za-z0-9-]))")
# What makes an old name the name of something else: a path of lab/, or a commit.
KEEPS_NAME = re.compile(r"(?:^|[/:])lab/\S*$|\b[0-9a-f]{7,40}:\S*$")
TODO_REF = re.compile(r"\b(?:TODO|FIXME)\(#(\d+)\)")
LINK_REF = re.compile(r"\bissues/(\d+)\b")
ISSUE_REF = re.compile(r"(?<![\w/&#])#(\d+)\b")
STRING = re.compile(r'"(?:[^"\\]|\\.)*"' r"|'(?:[^'\\\n]|\\.){2,}'")
CLOSING = re.compile(r"\b(?:close[sd]?|fix(?:e[sd])?|resolve[sd]?)\s+#(\d+)", re.I)
RANGE = r"\d+(?:\s?[-–]\s?\d+)?(?:,\s?\d+(?:\s?[-–]\s?\d+)?)*"
LINE_CITE = re.compile(rf"\bl\.\s?{RANGE}|\b[Ll]ines?\s{RANGE}|(?<=[\w)])\.[A-Za-z]{{1,5}}:{RANGE}"
                       rf"|#L\d+")
BACKTICK = re.compile(r"`([^`]+)`")
ALLOW_UNSAFE = re.compile(r"#!?\[\s*(?:allow|expect)\s*\([^)]*\bunsafe_code\b")
UNSAFE_REASON = re.compile(r"Why (?:safe code is not enough|`unsafe`)")
MIRI_TEST = re.compile(r"\bMiri test\b")
REVIEW = "docs/research/review-2026-12"
CARD_HEAD = re.compile(r"^## ([a-z0-9-]+)$", re.M)
CARD_ID = re.compile(r"(?<![\w/.#-])[a-z][a-z0-9]*-(?:19|20)\d\d-[a-z][a-z0-9]*(?:-[a-z0-9]+)*"
                     r"(?![\w-]|\.[a-z])")
CARD_LINK = re.compile(r"\]\(((?:[\w.-]+/)*cards\.md)#([^)]+)\)")
TEXT_EXT = {".md", ".py", ".rs", ".toml", ".yml", ".yaml", ".txt", ".sh", ".html", ".js", ".mjs"}
RECORDS = ("lab/", "bench/results/", "docs/research/")
FENCE = re.compile(r"^\s*(```|~~~)")
TICKED = re.compile(r"^\s*[-*] \[[xX]\]")
PATH_WORD = re.compile(r"[\w.+-]+(?:/[\w.+-]+)*/?")
PLACEHOLDER = set("$*?{}[]<>…%~|=")
FILE_EXT = {".rs", ".py", ".pyi", ".md", ".toml", ".yml", ".yaml", ".json", ".sh", ".txt",
            ".lock", ".html", ".js", ".mjs", ".ts", ".css", ".svg", ".tsv", ".csv"}
TEST_NAME = re.compile(r"[a-z][a-z0-9]*(?:_[a-z0-9]+){3,}")
WORD = re.compile(r"\w+")
REMOVED_DEF = re.compile(r"^-.*?\b(?:fn|def)\s+(\w+)", re.M)
# Words shaped like a card id that name something else.
NOT_CARDS = {"sk-2005-sym": "a LAW graph", "gsh-2015-host": "a LAW graph"}


def tracked(root):
    try:
        out = subprocess.run(["git", "-C", str(root), "ls-files"], capture_output=True,
                             text=True, check=True).stdout
        return out.split()
    except (OSError, subprocess.CalledProcessError):
        return [str(p.relative_to(root)) for p in root.rglob("*") if p.is_file()]


def read(path):
    """The text of a file; empty when it is binary, or gone from the working tree."""
    try:
        return path.read_text(encoding="utf-8")
    except (UnicodeDecodeError, FileNotFoundError, IsADirectoryError):
        return ""


def check_code(root, files, closed, opened):
    """Findings as (place, message), like every check. OPENED is None when it is not known."""
    out = []
    for rel in files:
        if (not rel.startswith(tuple(d + "/" for d in CODE_DIRS))
                or rel.startswith((*RECORDS, "tools/test_"))
                or pathlib.PurePath(rel).suffix not in CODE_EXT):
            continue
        for k, line in enumerate(read(root / rel).splitlines(), 1):
            refs = set(TODO_REF.findall(line)) | set(LINK_REF.findall(line))
            if not (rel.startswith("bench/specs/") and PROVENANCE.search(line)):
                for s in STRING.findall(line):
                    if " " in s:  # prose; a bare "#1" is data
                        refs |= set(ISSUE_REF.findall(s))
            others = {int(n) for n in ISSUE_REF.findall(line) + LINK_REF.findall(line)} - closed
            if others if opened is None else others & opened:
                continue
            out += [(f"{rel}:{k}", f"#{n} is closed; name the open issue that holds the rest, "
                                   f"or remove the reference")
                    for n in sorted(refs) if int(n) in closed]
    return out


def check_old_names(root, files):
    return [(f"{rel}:{k}", f"cites '{m.group()}' of the old plan; an issue is #N "
                           f"(docs/research/issue-names.md)")
            for rel in files if not rel.startswith(RECORDS)
            for k, line in enumerate(read(root / rel).splitlines(), 1)
            for m in OLD_NAME.finditer(line)
            if not KEEPS_NAME.search(re.split(r"[\s`'\"(|]", line[:m.start()])[-1])]


def check_line_numbers(files, bodies):
    basenames = {pathlib.PurePath(f).name for f in files}
    out = []
    for place, body in bodies.items():
        for k, line in enumerate(body.splitlines(), 1):
            for m in LINE_CITE.finditer(line):
                before = BACKTICK.findall(line[:m.start()])
                cited = before[-1] if before else ""
                name = pathlib.PurePath(cited.split(":")[0]).name
                if "." in name and " " not in cited and name not in basenames:
                    continue  # a file outside the repository: its lines do not move
                out.append((f"{place}:{k}", f"cites a line number ('{m.group(0).strip()}'); "
                                            f"cite the item instead"))
    return out


def unsafe_modules(root, files):
    """The tracked Rust files outside lab/ that allow `unsafe_code`."""
    out = []
    for rel in files:
        if not rel.endswith(".rs") or rel.startswith("lab/"):
            continue
        code = (line for line in read(root / rel).splitlines() if not line.lstrip().startswith("//"))
        if any(ALLOW_UNSAFE.search(line) for line in code):
            out.append(rel)
    return sorted(out)


def check_unsafe(root, files):
    out = []
    for rel in unsafe_modules(root, files):
        doc = "\n".join(line.lstrip()[3:] for line in
                        (root / rel).read_text(encoding="utf-8").splitlines()
                        if line.lstrip().startswith("//!"))
        doc = " ".join(doc.split())
        for pattern, what in ((UNSAFE_REASON, "why safe code is not enough"),
                              (MIRI_TEST, "its Miri test")):
            if not pattern.search(doc):
                out.append((rel, f"allows `unsafe_code`; its module comment (//!) must say "
                                 f"{what} ('{pattern.pattern}')"))
    return out


def check_card_ids(root, files, bodies):
    cards = {rel: set(CARD_HEAD.findall(read(root / rel)))
             for rel in files if rel.startswith(REVIEW + "/") and rel.endswith("/cards.md")}
    ids = set().union(*cards.values())
    texts = {rel: read(root / rel) for rel in files
             if pathlib.PurePath(rel).suffix in TEXT_EXT}
    out = []
    for place, text in {**texts, **bodies}.items():
        for k, line in enumerate(text.splitlines(), 1):
            if place in cards and CARD_HEAD.fullmatch(line):
                continue
            for key in CARD_ID.findall(line):
                if key not in ids and key not in NOT_CARDS:
                    out.append((f"{place}:{k}", f"cites '{key}', which is no card of the review "
                                                f"of 2026-12 (a `## {key}` in a cards.md)"))
            for target, key in CARD_LINK.findall(line):
                path = posixpath.normpath(posixpath.join(posixpath.dirname(place), target))
                if key not in cards.get(path, ()):
                    out.append((f"{place}:{k}", f"links {target}#{key}, which is no heading "
                                                f"of {path}"))
    return out


def spans(text):
    """(line number, inline code span) of a Markdown text, outside fenced blocks and
    ticked boxes."""
    fenced = False
    for k, line in enumerate(text.splitlines(), 1):
        if FENCE.match(line):
            fenced = not fenced
        elif not fenced and not TICKED.match(line):
            for span in BACKTICK.findall(line):
                yield k, span


def cited_path(word):
    """The repository path a word of a span cites, or None."""
    word = word.strip("\"'(),;.")
    word = re.sub(r"(?:::[\w:]+|#[\w-]+|:\d+(?:[-–]\d+)?)$", "", word)
    if word.startswith("./"):
        word = word[2:]
    if (not word or word.startswith("/") or "://" in word or PLACEHOLDER & set(word)
            or not PATH_WORD.fullmatch(word) or word.startswith(".") and "/" not in word):
        return None
    if "/" in word.rstrip("/") or pathlib.PurePath(word).suffix in FILE_EXT:
        return word
    return None


def history(root):
    """The paths that git history deleted (renames count as deletions), and the names of
    the Rust functions and Python definitions it removed."""
    def git(*args):
        return subprocess.run(["git", "-C", str(root), *args], capture_output=True,
                              text=True).stdout
    paths = git("log", "--format=", "--name-only", "--no-renames", "--diff-filter=D")
    removed = git("log", "--format=", "-p", "--no-renames", "--", "*.rs", "*.py")
    names = set(REMOVED_DEF.findall(removed))
    return set(paths.split()), names


def suffixes(paths):
    """Each path, each of its directories, and every tail of these after a `/`."""
    out = set()
    for p in paths:
        parts = p.split("/")
        for end in range(1, len(parts) + 1):
            for start in range(end):
                out.add("/".join(parts[start:end]))
    return out


def check_citations(root, files, bodies):
    deleted, removed = history(root)
    live = [f for f in files if not f.startswith("lab/")]
    present = suffixes(live)
    gone = suffixes(p for p in deleted if not p.startswith("lab/"))
    words = set()
    for rel in live:
        if not rel.startswith(RECORDS) and pathlib.PurePath(rel).suffix in CODE_EXT:
            words |= set(WORD.findall(read(root / rel)))
    crates = {f.split("/")[1][len("everygraph-"):] for f in live
              if f.startswith("crates/everygraph-")}
    docs = {f: read(root / f) for f in files
            if f.endswith(".md") and not f.startswith((*RECORDS, "docs/reports/"))}
    out = []
    for place, text in {**docs, **bodies}.items():
        here = posixpath.dirname(place)
        for k, span in spans(text):
            name = re.sub(r"^(?:[\w./-]+::)+|\(\)$", "", span)
            if TEST_NAME.fullmatch(name):
                if name in removed and name not in words:
                    out.append((f"{place}:{k}", f"cites the test `{name}`, which no code "
                                                f"names any more"))
                continue
            for word in span.split():
                path = cited_path(word)
                if path is None or path.startswith(("lab/", "bench/results/")):
                    continue
                path = path.rstrip("/")
                forms = {path}
                if path.startswith("../"):
                    forms = {posixpath.normpath(posixpath.join(here, path))}
                elif path.split("/")[0] in crates:
                    forms.add(f"everygraph-{path}")
                if not forms & present and forms & gone:
                    out.append((f"{place}:{k}", f"cites `{path}`, which no longer exists"))
    return out


def check(root, closes="", closed=None, opened=None, bodies=None):
    """The errors. With --github, `closed` and `opened` hold the numbers of GitHub's issues
    and `bodies` the text of the open ones as {"#N": body}; without it the checks read the
    tree alone."""
    files, bodies = tracked(root), bodies or {}
    closed = set(closed or ()) | {int(n) for n in CLOSING.findall(closes or "")}
    findings = (check_code(root, files, closed, opened) + check_old_names(root, files)
                + check_line_numbers(files, bodies) + check_unsafe(root, files)
                + check_card_ids(root, files, bodies) + check_citations(root, files, bodies))
    return [f"{place}: {message}" for place, message in findings]


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--root", type=pathlib.Path,
                    default=pathlib.Path(__file__).resolve().parents[2],
                    help="repository root (default: two levels above this script)")
    ap.add_argument("--closes", default="",
                    help="text whose 'Closes #N' issues count as closed (a pull request body)")
    ap.add_argument("--github", action="store_true",
                    help="also the checks that read the issues on GitHub")
    ap.add_argument("--unsafe", action="store_true",
                    help="print the Rust files that allow `unsafe_code`, and nothing else")
    args = ap.parse_args()
    if args.unsafe:
        print("\n".join(unsafe_modules(args.root.resolve(), tracked(args.root.resolve()))))
        return 0
    root, closed, opened, bodies = args.root.resolve(), None, None, None
    if args.github:
        listed = issues.fetch(root)
        closed = {i["number"] for i in listed if i["state"] == "CLOSED"}
        opened = {i["number"] for i in listed} - closed
        bodies = {f"#{n}": i["body"] for n, i in issues.plan(listed, issues.owner()).items()
                  if n not in closed}
    errors = check(root, args.closes, closed, opened, bodies)
    for e in errors:
        print(f"FAIL {e}")
    read_too = f"the tree and {len(bodies)} open issues" if args.github else "the tree only"
    print(f"{len(errors)} problem(s)" if errors else "OK", f"({read_too})")
    return 1 if errors else 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except issues.Failed as e:
        sys.exit(f"FAIL {e}")
