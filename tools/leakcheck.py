#!/usr/bin/env python3
"""Check a draft (issue, comment, answer) before it leaves the site.

    python3 tools/leakcheck.py draft.txt --src r.cdl --src r.cfg [--src out.jsonl] [--deny deny.txt]

Fails (exit 1) and lists the lines when the draft contains:
  - a name (identifier) that appears in any --src file (netlist, rules, tool output, log)
    and is not already public: not a word of this repository's sources and docs,
    and not a placeholder (one letter + digits: A, N1, X12);
  - a line matching a regex of the --deny file (one regex per line, # comments);
  - an absolute / home path, URL (other than this repository), e-mail, IP address;
  - a number of 7+ digits (write chip scale as a magnitude);
  - more than 20 lines, a line over 72 characters, a netlist (N:) over 12 lines.

On success prints `L: ok <8 hex>`, a stamp of the checked text; put that line in the
issue. There is no option to skip a check. Standard library only (Python 3.6+).
"""
import argparse
import hashlib
import os
import re
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
REPO_URL = "github.com/lemoncake200/circuit-sim-accel"
TOKEN = re.compile(r"[A-Za-z_][A-Za-z0-9_]*")
TOKEN_B = re.compile(rb"[A-Za-z_][A-Za-z0-9_]*")
PLACEHOLDER = re.compile(r"[A-Z][0-9]*\Z")
MAX_LINES, MAX_COLS, MAX_NET = 20, 72, 12

# Public text of the repository whose words reveal nothing: (directory part, suffixes).
PUBLIC = [
    ("", (".md",)),
    ("/src/", (".rs",)),
    ("/tests/", (".rs", ".cdl", ".cfg")),
    ("/benches/", (".py",)),
    ("/skill/", (".il",)),
]

PATTERNS = [
    (re.compile(r"(?:^|[\s\"'(=:,])(?:~/?|/)[\w.+-]+/[\w.+-]+"), "absolute or home path"),
    (re.compile(r"\b[A-Za-z]:\\"), "Windows path"),
    (re.compile(r"[\w.+-]+@[\w-]+\.[\w.-]+"), "e-mail address"),
    (re.compile(r"\b\d{1,3}(?:\.\d{1,3}){3}\b"), "IP address"),
    (re.compile(r"(?<![\w.])\d{1,3}(?:,\d{3}){2,}(?![\d,])|(?<![\w.])\d{7,}(?![\w.])"),
     "number of 7+ digits (write chip scale as a magnitude, e.g. 'hundreds of millions')"),
]
URL = re.compile(r"https?://\S+")


def public_words():
    words = set()
    seen = 0
    for dirpath, dirnames, filenames in os.walk(ROOT):
        dirnames[:] = [d for d in dirnames if d not in ("target", ".git", "node_modules", "dist")]
        rel = "/" + os.path.relpath(dirpath, ROOT).replace(os.sep, "/") + "/"
        for f in filenames:
            for part, sufs in PUBLIC:
                if part in rel and f.endswith(sufs):
                    with open(os.path.join(dirpath, f), "rb") as fh:
                        words.update(w.upper() for w in TOKEN_B.findall(fh.read()))
                    seen += 1
                    break
    if seen < 20:
        sys.exit("leakcheck: run it from the repository source tree (tools/leakcheck.py); "
                 "public sources not found under " + ROOT)
    return {w.decode() for w in words}


def site_names(paths, wanted):
    """Names among `wanted` (upper case) that occur in any of the site files."""
    found = {}
    want = {w.encode() for w in wanted}
    for p in paths:
        with open(p, "rb") as fh:
            tail = b""
            while True:
                chunk = fh.read(1 << 23)
                if not chunk:
                    break
                buf = tail + chunk
                cut = max(buf.rfind(b"\n"), 0)
                block, tail = buf[:cut], buf[cut:]
                for t in set(TOKEN_B.findall(block.upper())) & want:
                    found.setdefault(t.decode(), p)
            for t in set(TOKEN_B.findall(tail.upper())) & want:
                found.setdefault(t.decode(), p)
    return found


def stamp(lines):
    body = "".join("".join(l.split()) for l in lines if not l.startswith("L:"))
    return hashlib.sha256(body.encode()).hexdigest()[:8]


def check(text, srcs, deny):
    lines = text.splitlines()
    while lines and not lines[-1].strip():
        lines.pop()
    problems = []

    content = [l for l in lines if not l.startswith("L:")]
    if len(content) > MAX_LINES:
        problems.append((0, "%d lines (max %d)" % (len(content), MAX_LINES)))
    net, in_net = 0, False
    for i, l in enumerate(lines, 1):
        if len(l) > MAX_COLS:
            problems.append((i, "%d characters (max %d)" % (len(l), MAX_COLS)))
        if re.match(r"[A-Z]:", l):
            in_net = l.startswith("N:")
        elif in_net and l.strip():
            net += 1
    if net > MAX_NET:
        problems.append((0, "netlist N: has %d lines (max %d)" % (net, MAX_NET)))

    for i, l in enumerate(lines, 1):
        for pat, why in PATTERNS:
            if pat.search(l):
                problems.append((i, why))
        for u in URL.findall(l):
            if REPO_URL not in u:
                problems.append((i, "URL outside this repository"))
        for rx in deny:
            if rx.search(l):
                problems.append((i, "matches deny pattern /%s/" % rx.pattern))

    tokens = {}
    for i, l in enumerate(lines, 1):
        if l.startswith("L:"):
            continue
        for t in TOKEN.findall(l):
            u = t.upper()
            if len(u) >= 2 and not PLACEHOLDER.match(u):
                tokens.setdefault(u, []).append(i)
    if tokens:
        pub = public_words()
        hits = site_names(srcs, set(tokens) - pub)
        for name in sorted(hits):
            for i in tokens[name]:
                problems.append((i, "name from %s: %s (replace with A, B, N1 ...)"
                                 % (os.path.basename(hits[name]), name)))
    return lines, problems


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("draft")
    ap.add_argument("--src", action="append", default=[], required=True,
                    help="site file whose names must not leave (netlist, rules, output, log); repeat")
    ap.add_argument("--deny", action="append", default=[],
                    help="file of regexes, one per line (company, product, project, tool, people names)")
    a = ap.parse_args()
    for p in [a.draft] + a.src + a.deny:
        if not os.path.isfile(p):
            sys.exit("leakcheck: file not found: %s" % p)
    deny = []
    for p in a.deny:
        with open(p, encoding="utf-8") as fh:
            for l in fh:
                l = l.strip()
                if l and not l.startswith("#"):
                    deny.append(re.compile(l, re.I))
    with open(a.draft, encoding="utf-8") as fh:
        text = fh.read()
    lines, problems = check(text, a.src, deny)
    if problems:
        for i, why in sorted(problems):
            print("leakcheck: %s: %s" % ("line %d" % i if i else "draft", why))
        print("leakcheck: FAILED (%d). Fix the draft and run again; do not show it." % len(problems))
        sys.exit(1)
    print("L: ok %s" % stamp(lines))


if __name__ == "__main__":
    main()
