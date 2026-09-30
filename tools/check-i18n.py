#!/usr/bin/env python3
# Gamepad Shell - translation checks
#
# Run from anywhere; needs gettext's xgettext and msgfmt on PATH.
#
#   tools/check-i18n.py            # all checks
#   tools/check-i18n.py --update   # regenerate po/gamepad-shell.pot and
#                                  # po/POTFILES first, merge into every .po
#
# Checks:
#  * po/POTFILES lists exactly the shell sources that mark strings;
#  * po/gamepad-shell.pot is up to date with the sources;
#  * every language in po/LINGUAS has a .po that compiles with
#    `msgfmt --check` (which also validates {placeholder} names, since
#    xgettext flags those strings rust-format) and translates every
#    message, with no fuzzy entries;
#  * on-screen keyboard keycaps (msgctxt "keycap") stay short enough
#    to fit a key;
#  * no obviously user-visible string literal was left unmarked in the
#    shell's UI code (a heuristic - see UNMARKED_PATTERNS).
#
# Copyright (C) 2026 Canonical Ltd.
# SPDX-License-Identifier: GPL-3.0-or-later

import argparse
import os
import re
import subprocess
import sys
import tempfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
PO = os.path.join(ROOT, "po")
SRC = os.path.join(ROOT, "shell", "src")
DOMAIN = "gamepad-shell"
POT = os.path.join(PO, DOMAIN + ".pot")

XGETTEXT_ARGS = [
    "--language=Rust",
    "--from-code=UTF-8",
    "--add-comments=TRANSLATORS",
    "--keyword=gettext",
    "--keyword=ngettext:1,2",
    "--keyword=pgettext:1c,2",
    "--keyword=N_",
    "--package-name=" + DOMAIN,
    "--msgid-bugs-address=https://github.com/kenvandine/gamepad-shell/issues",
    "--sort-by-file",
    "--no-wrap",
]

MARK_RE = re.compile(r'\b(?:gettext|ngettext|pgettext|N_)\(\s*"')

# Calls whose string-literal argument is almost always user-visible.
UNMARKED_PATTERNS = [
    re.compile(r'Label::new\(Some\("([^"]+)"\)'),
    re.compile(r'Button::with_label\("([^"]+)"\)'),
    re.compile(r'\.set_label\("([^"]+)"\)'),
    re.compile(r'\.set_text\("([^"]+)"\)'),
    re.compile(r'\.set_tooltip_text\(Some\("([^"]+)"\)'),
    re.compile(r'\.set_placeholder_text\(Some\("([^"]+)"\)'),
    re.compile(r'\.set_title\(Some\("([^"]+)"\)'),
]
# Literals that need no translation: symbols, numbers, placeholders.
NEUTRAL = re.compile(r'^[\W\d_]*$|^\{\w*\}$')

# Longest keycap translation allowed, in characters.
KEYCAP_MAX = 8


def rel(path):
    return os.path.relpath(path, ROOT)


def marked_sources():
    found = []
    for dirpath, _, files in os.walk(SRC):
        if os.sep + "bin" in dirpath[len(SRC):]:
            continue
        for name in files:
            if name.endswith(".rs"):
                path = os.path.join(dirpath, name)
                with open(path, encoding="utf-8") as f:
                    if MARK_RE.search(f.read()):
                        found.append(rel(path))
    # i18n.rs itself only wraps the functions.
    return sorted(p for p in found if not p.endswith("shell/src/i18n.rs"))


def read_list(path):
    if not os.path.exists(path):
        return []
    with open(path, encoding="utf-8") as f:
        return [l.strip() for l in f if l.strip() and not l.startswith("#")]


def generate_pot(sources, out):
    subprocess.run(["xgettext", *XGETTEXT_ARGS, "--directory=" + ROOT, "-o", out, *sources], check=True)


def xgettext_supports_rust():
    """Rust extraction needs gettext >= 0.24; older xgettext can still
    run every check except template freshness."""
    try:
        result = subprocess.run(["xgettext", "--language=Rust", "-o", os.devnull, os.path.join(SRC, "i18n.rs")],
                                capture_output=True)
    except OSError:
        return False
    return result.returncode == 0


def pot_body(path):
    """The .pot minus its header (dates etc.), for comparison."""
    with open(path, encoding="utf-8") as f:
        text = f.read()
    return text.split('\n\n', 1)[1] if '\n\n' in text else text


def parse_po(path):
    """[(msgctxt, msgid, [msgstr...], fuzzy)] - enough for our checks."""
    entries = []
    ctx = msgid = None
    strs = []
    fuzzy = False
    cur = None
    obsolete = False

    def flush():
        nonlocal ctx, msgid, strs, fuzzy
        if msgid is not None and not obsolete:
            entries.append((ctx, msgid, strs, fuzzy))
        ctx, msgid, strs, fuzzy = None, None, [], False

    def unq(s):
        escapes = {"n": "\n", "t": "\t", '"': '"', "\\": "\\"}
        return re.sub(r'\\(.)', lambda m: escapes.get(m.group(1), m.group(1)), s.strip()[1:-1])

    with open(path, encoding="utf-8") as f:
        for line in f:
            line = line.rstrip("\n")
            if not line.strip():
                flush()
                obsolete = False
                cur = None
                continue
            if line.startswith("#~"):
                obsolete = True
                continue
            if line.startswith("#,") and "fuzzy" in line:
                fuzzy = True
                continue
            if line.startswith("#"):
                continue
            if line.startswith("msgctxt "):
                ctx, cur = unq(line[8:]), "ctx"
            elif line.startswith("msgid_plural "):
                cur = "plural"
            elif line.startswith("msgid "):
                msgid, cur = unq(line[6:]), "id"
            elif line.startswith("msgstr"):
                strs.append(unq(line.split(" ", 1)[1]))
                cur = "str"
            elif line.startswith('"'):
                value = unq(line)
                if cur == "ctx":
                    ctx += value
                elif cur == "id":
                    msgid += value
                elif cur == "str":
                    strs[-1] += value
        flush()
    return entries


def all_sources():
    for dirpath, _, files in os.walk(SRC):
        if os.sep + "bin" in dirpath[len(SRC):]:
            continue
        for name in sorted(files):
            if name.endswith(".rs"):
                yield rel(os.path.join(dirpath, name))


def check_unmarked():
    problems = []
    for source in all_sources():
        path = os.path.join(ROOT, source)
        with open(path, encoding="utf-8") as f:
            in_tests = False
            for number, line in enumerate(f, 1):
                if line.startswith("#[cfg(test)]"):
                    in_tests = True
                if in_tests:
                    continue
                for pattern in UNMARKED_PATTERNS:
                    for match in pattern.finditer(line):
                        if not NEUTRAL.match(re.sub(r'\\u\{[0-9A-Fa-f]+\}', '', match.group(1))):
                            problems.append(f"{source}:{number}: unmarked user-visible string {match.group(1)!r}")
    return problems


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--update", action="store_true", help="regenerate POTFILES and the .pot, merge into .po files")
    args = parser.parse_args()

    problems = []
    sources = marked_sources()
    potfiles = os.path.join(PO, "POTFILES")

    if args.update:
        if not xgettext_supports_rust():
            sys.exit("xgettext with Rust support (gettext >= 0.24) is needed to generate the template")
        with open(potfiles, "w", encoding="utf-8") as f:
            f.write("# Generated by tools/check-i18n.py --update; files with translatable strings.\n")
            f.write("\n".join(sources) + "\n")
        generate_pot(sources, POT)
        for lang in read_list(os.path.join(PO, "LINGUAS")):
            po = os.path.join(PO, lang + ".po")
            if os.path.exists(po):
                subprocess.run(["msgmerge", "--quiet", "--update", "--backup=none", "--no-fuzzy-matching", "--no-wrap", po, POT], check=True)

    if read_list(potfiles) != sources:
        problems.append("po/POTFILES is out of date (run tools/check-i18n.py --update)")

    with tempfile.TemporaryDirectory() as tmp:
        if xgettext_supports_rust():
            fresh = os.path.join(tmp, "fresh.pot")
            generate_pot(sources, fresh)
            if not os.path.exists(POT) or pot_body(fresh) != pot_body(POT):
                problems.append(f"{rel(POT)} is out of date (run tools/check-i18n.py --update)")
        elif not os.path.exists(POT):
            sys.exit("xgettext with Rust support (gettext >= 0.24) is needed to generate the template")
        else:
            print(f"note: xgettext lacks Rust support; not checking that {rel(POT)} is fresh", file=sys.stderr)
            fresh = POT
        wanted = {(c, i) for c, i, _, _ in parse_po(fresh) if i}

        for lang in read_list(os.path.join(PO, "LINGUAS")):
            po = os.path.join(PO, lang + ".po")
            if not os.path.exists(po):
                problems.append(f"po/{lang}.po missing (listed in po/LINGUAS)")
                continue
            result = subprocess.run(["msgfmt", "--check", "-o", os.devnull, po], capture_output=True, text=True)
            if result.returncode:
                problems.append(f"po/{lang}.po: msgfmt --check failed:\n{result.stderr}")
            have = {}
            for ctx, msgid, strs, fuzzy in parse_po(po):
                if not msgid:
                    continue
                have[(ctx, msgid)] = strs
                if fuzzy:
                    problems.append(f"po/{lang}.po: fuzzy entry {msgid!r}")
                elif not strs or not all(strs):
                    problems.append(f"po/{lang}.po: untranslated {msgid!r}")
                if ctx == "keycap":
                    for s in strs:
                        if len(s) > max(KEYCAP_MAX, len(msgid)):
                            problems.append(f"po/{lang}.po: keycap {msgid!r} -> {s!r} longer than {KEYCAP_MAX} characters")
            for key in sorted(wanted - have.keys(), key=str):
                problems.append(f"po/{lang}.po: missing {key[1]!r}" + (f" (context {key[0]!r})" if key[0] else ""))

    problems += check_unmarked()

    for problem in problems:
        print(problem, file=sys.stderr)
    if problems:
        print(f"\n{len(problems)} i18n problem(s)", file=sys.stderr)
        return 1
    print(f"i18n OK: {len(sources)} source files, {len(read_list(os.path.join(PO, 'LINGUAS')))} languages")
    return 0


if __name__ == "__main__":
    sys.exit(main())
