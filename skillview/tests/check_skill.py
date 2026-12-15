#!/usr/bin/env python3
"""Static checks for the SKILL package in ../skill (no Virtuoso needed).

What it checks, per .il file:
- parentheses balance outside strings and comments;
- every function called as `name(` is defined in the package
  (`procedure(name(...`), or listed below as a core SKILL function or as a
  Virtuoso API function (the Virtuoso list mirrors the verification table in
  ../README.md: a call that is not listed there fails the check, so a new
  Virtuoso call cannot slip in without being listed);
- procedure names in callback strings ("csaFoo()") and quoted symbols used as
  procedures ('csaFoo) are defined;
- every global `csa...` variable that is read is also assigned somewhere;
- a cond clause written as `((f(x)) ...)` (a call wrapped in an extra pair of
  parentheses: SKILL would call the result).

It does NOT run SKILL: wrong keyword names, argument types and Virtuoso
behaviour still need a real Virtuoso. Usage: check_skill.py [DIR]
"""
import os
import re
import sys

# Core SKILL (language, lists, strings, tables, files, regex). Standard in
# every Virtuoso version.
CORE = set("""
and append append1 apply assoc atoi buildString caar cadar cadadr caadr cadr car cdr
close cond cons createDir equal eq error errset fprintf funcall get gets getq
getWorkingDir if infile integerp isCallable isDir isFile lambda last length let list
listp load makeTable mapcan mapcar max member min mod not nth null or outfile
parseString prog printf procedure putprop return reverse rexCompile rexExecute
rexMatchp setof sprintf strcat stringToSymbol stringp strlen substring t unless upperCase
warn when while for foreach boundp
""".split())

# Virtuoso API (graphics editor, DB, UI, IPC): keep in sync with the table in
# ../README.md ("Virtuoso 함수별 상태").
VIRTUOSO = set("""
dbOpenCellViewByType dbFindAnyInstByName dbFindNetByName
geCreateHilightSet geAddHilightFig geDeleteHilightSet geIsValidHilightSet geOpen
geGetTopLevelCellView geGetWindowCellView
hiGetCurrentWindow hiGetWindowList hiRedraw hiZoomIn hiEnqueueCmd
hiCreateListBoxField hiGetListBoxValue hiCreateCyclicField hiCreateBooleanButton
hiCreateButton hiCreateAppForm hiDisplayForm hiCreateStringField hiGetCurrentForm hiDisplayAppDBox
ipcBeginProcess ipcIsAliveProcess ipcKillProcess view
""".split())

# Globals the user sets before loading the package (csaInit.il).
USER_SET = {"csaSkillDir", "csaSiteFile"}


def strip(src):
    """Source with strings and comments blanked (same length, newlines kept);
    also returns the string literals with their offsets."""
    out = []
    strings = []
    i, n = 0, len(src)
    while i < n:
        c = src[i]
        if c == '"':
            j = i + 1
            while j < n and src[j] != '"':
                j += 2 if src[j] == "\\" else 1
            strings.append((i, src[i + 1:j]))
            out.append('"' + re.sub(r"[^\n]", " ", src[i + 1:j]) + '"')
            i = j + 1
        elif c == ";":
            j = src.find("\n", i)
            j = n if j < 0 else j
            out.append(" " * (j - i))
            i = j
        elif src.startswith("/*", i):
            j = src.find("*/", i + 2)
            j = n if j < 0 else j + 2
            out.append(re.sub(r"[^\n]", " ", src[i:j]))
            i = j
        else:
            out.append(c)
            i += 1
    return "".join(out), strings


def line_of(text, pos):
    return text.count("\n", 0, pos) + 1


def check(dirpath):
    files = sorted(f for f in os.listdir(dirpath) if f.endswith(".il"))
    errors = []
    code = {}
    strings = {}
    defined = set()
    assigned = set()
    for f in files:
        src = open(os.path.join(dirpath, f), encoding="utf-8").read()
        c, s = strip(src)
        code[f], strings[f] = c, s
        depth = 0
        for i, ch in enumerate(c):
            if ch == "(":
                depth += 1
            elif ch == ")":
                depth -= 1
                if depth < 0:
                    errors.append(f"{f}:{line_of(c, i)}: unbalanced ')'")
                    depth = 0
        if depth:
            errors.append(f"{f}: {depth} unclosed '('")
        for m in re.finditer(r"\bprocedure\(\s*(\w+)\(", c):
            defined.add(m.group(1))
        for m in re.finditer(r"\b(csa\w*)\s*=(?!=)", c):
            assigned.add(m.group(1))
    for f in files:
        c = code[f]
        defs = {m.start(1) for m in re.finditer(r"\bprocedure\(\s*(\w+)\(", c)}
        for m in re.finditer(r"(?<![\w'>.~-])([A-Za-z_]\w*)\(", c):
            name = m.group(1)
            if m.start(1) in defs or name in defined or name in CORE or name in VIRTUOSO:
                continue
            errors.append(f"{f}:{line_of(c, m.start())}: call of unknown function {name}() "
                          "(not defined here, not in the CORE / VIRTUOSO lists)")
        for m in re.finditer(r"(?<![\w])\(\(\s*!?\s*[A-Za-z_]\w*\(", c):
            errors.append(f"{f}:{line_of(c, m.start())}: '((f(' looks like a cond test in extra parentheses")
        for m in re.finditer(r"'(csa\w+)", c):
            name = m.group(1)
            # 'csaFoo as a procedure: funcall target, handler, hook default
            if name not in defined and name not in assigned and name not in USER_SET:
                errors.append(f"{f}:{line_of(c, m.start())}: quoted symbol '{name} is not a defined procedure")
        for pos, s in strings[f]:
            for m in re.finditer(r"\b(csa\w+)\(", s):
                if m.group(1) not in defined:
                    errors.append(f"{f}:{line_of(c, pos)}: callback string calls undefined {m.group(1)}()")
        for m in re.finditer(r"(?<![\w'?])(csa\w+)\b(?!\s*\()", c):
            name = m.group(1)
            if name in assigned or name in defined or name in USER_SET:
                continue
            errors.append(f"{f}:{line_of(c, m.start())}: global {name} is read but never assigned")
    return files, defined, errors


def selftest():
    """The checker must catch each kind of mistake it claims to."""
    import tempfile
    bad = {
        "paren": "procedure(csaA() printf(\"x\")\n",
        "unknown": "procedure(csaA() csaTypo())\n",
        "virtuoso": "procedure(csaA() geNewThing())\n",
        "cond": "procedure(csaA(x) cond(((null(x)) 1) (t 2)))\n",
        "callback": "procedure(csaA() hiCreateButton(?callback \"csaMissing()\"))\n",
        "symbol": "procedure(csaA() funcall('csaMissing))\n",
        "global": "procedure(csaA() csaNeverSet)\n",
    }
    good = ("csaG = 1 ; comment with ( and csaNope()\n"
            "procedure(csaA(x) cond((null(x) csaG) (t \"a ( string\")))\n"
            "procedure(csaB() funcall('csaA nil) hiCreateButton(?callback \"csaA(1)\"))\n")
    ok = True
    for name, src in list(bad.items()) + [("good", good)]:
        with tempfile.TemporaryDirectory() as d:
            open(os.path.join(d, "x.il"), "w").write(src)
            _, _, errs = check(d)
        if (name == "good") == bool(errs):
            print(f"selftest {name}: {'unexpected' if errs else 'missed'} {errs}")
            ok = False
    print("check_skill selftest:", "ok" if ok else "FAILED")
    return ok


def main():
    if sys.argv[1:] == ["--selftest"]:
        sys.exit(0 if selftest() else 1)
    d = sys.argv[1] if len(sys.argv) > 1 else os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "skill")
    files, defined, errors = check(d)
    for e in errors:
        print(e)
    print(f"check_skill: {len(files)} files, {len(defined)} procedures, {len(errors)} problems")
    sys.exit(1 if errors else 0)


if __name__ == "__main__":
    main()
