#!/usr/bin/env python3
"""Interface audit: docs/INTERFACES.md and docs/RPC.md against the code, in both directions.

Run from anywhere as `python3 -I tools/check-interfaces.py [--verbose]`. Standard library
only. Every name list is derived from the sources; nothing is hard-coded here except where
to look (files, the `match` that dispatches, the doc section titles).

Exit status: 0 when docs and code agree, 1 with the list of differences, 2 when a file or
an anchor (a section, a `match`) is missing, i.e. the audit itself needs updating.

Checks:
  1. settings     Ermine's own settings (`EXTRA` in tools/gen-settings.py, the tail of
                  settings.rs) are exactly INTERFACES.md's settings table; every dotted
                  setting-like name either doc mentions is a setting.
  2. commands     every command and flag INTERFACES.md names exists in commands.rs; every
                  Ermine-only command or flag (inside `// Ermine-only:` ... `// Ermine-only
                  end.` in commands.rs, regions do not nest) is named there.
  3. rpc          RPC.md's method and event tables against the dispatcher `match` in
                  shell/rpc.rs and the `rpc_emit` call sites; the requests the browser
                  sends clients (`command.invoke`) are in RPC.md; INTERFACES.md's
                  namespace list covers every method; ermine-cli and the Rust SDK only
                  call methods that exist.
  4. cli          ermine-cli subcommands and options: INTERFACES.md, RPC.md's usage block
                  and the `--help` text against the `match` arms in ermine-cli.
  5. env          INTERFACES.md's environment table and its "Not promised" list against
                  `std::env::var`/`var_os` reads.
  6. removed      every name in `REMOVED` (removed.rs: settings and commands 1.0.0 removed,
                  kept for their messages) is a row of INTERFACES.md's "Removed in 1.0.0"
                  table with its replacement, and the table lists nothing else; a removed
                  name is no setting or command any more, its replacement is one.
  7. pages        INTERFACES.md's `ermine://` pages against the `match head` in pages.rs.
  8. unsupported  every `(setting, value)` in config.rs's `UNSUPPORTED_VALUES` (qutebrowser
                  values Ermine refuses) names a setting, and a paragraph of INTERFACES.md
                  names both.
  9. ermine flags the flags and subcommands (`store`) `ermine` handles (the `match` in
                  main.rs's `handle_cli_flags` and the `a == "-f"` tests) against
                  INTERFACES.md's usage block and the `--help` text.
"""

import ast
import functools
import os
import re
import sys
import textwrap
import time
from collections import namedtuple

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
INTERFACES = "docs/INTERFACES.md"
RPC_DOC = "docs/RPC.md"
SETTINGS_RS = "crates/ermine-core/src/settings.rs"
GEN_SETTINGS = "tools/gen-settings.py"
COMMANDS_RS = "crates/ermine-core/src/commands.rs"
CONFIG_RS = "crates/ermine-core/src/config.rs"
REMOVED_RS = "crates/ermine-core/src/removed.rs"
RPC_RS = "crates/ermine-app/src/shell/rpc.rs"
PAGES_RS = "crates/ermine-app/src/shell/pages.rs"
CLI_RS = "crates/ermine-cli/src/main.rs"
MAIN_RS = "crates/ermine-app/src/main.rs"
APP_SRC = "crates/ermine-app/src"
ENV_DIRS = ["crates/ermine-app/src", "crates/ermine-rpc", "crates/ermine-cli"]
CLIENT_DIRS = ["crates/ermine-cli", "crates/ermine-rpc"]


class AuditError(Exception):
    """The audit cannot run: a file, section or anchor it relies on is missing."""


def read(rel):
    try:
        with open(os.path.join(ROOT, rel), encoding="utf-8") as f:
            return f.read()
    except OSError as e:
        raise AuditError(f"cannot read {rel}: {e.strerror}") from None


def rust_files(*dirs):
    for d in dirs:
        for base, subdirs, files in os.walk(os.path.join(ROOT, d)):
            subdirs[:] = sorted(s for s in subdirs if s != "target")
            for f in sorted(files):
                if f.endswith(".rs"):
                    yield os.path.relpath(os.path.join(base, f), ROOT)


# ---------------------------------------------------------------------------------------
# A small Rust tokenizer. Working on tokens instead of lines makes every parser below
# indifferent to how rustfmt wraps a call, and keeps comments and strings apart.

Tok = namedtuple("Tok", "kind text line")

TOKEN_RE = re.compile(
    r"""
     (?P<comment>//[^\n]*)
    |(?P<block>/\*.*?\*/)
    |(?P<raw>b?r(?P<hashes>\#*)".*?"(?P=hashes))
    |(?P<str>b?"(?:\\.|[^"\\])*")
    |(?P<char>b?'(?:\\(?:x[0-9a-fA-F]{2}|u\{[0-9a-fA-F]+\}|.)|[^\\'\n])')
    |(?P<lifetime>'[A-Za-z_]\w*)
    |(?P<ident>[A-Za-z_]\w*|\d[\w.]*)
    |(?P<op>=>|::|==|\S)
    |(?P<ws>\s+)
    """,
    re.X | re.S,
)


def unescape(body):
    """The value of a Rust string literal's body (enough for names and help text)."""
    body = re.sub(r"\\\n\s*", "", body)  # line continuation
    return re.sub(r"\\(.)", lambda m: {"n": "\n", "t": "\t"}.get(m[1], m[1]), body)


_tokens = {}


def tokens(rel, comments=False):
    """Tokens of a Rust file: `str` (value), `char`, `ident`, `op`, and `comment` if asked."""
    if rel not in _tokens:
        src, out, line = read(rel), [], 1
        for m in TOKEN_RE.finditer(src):
            kind, text = m.lastgroup, m[0]
            if kind == "hashes":
                kind = "raw"
            if kind == "str":
                out.append(Tok("str", unescape(text[text.index('"') + 1 : -1]), line))
            elif kind == "raw":
                q = text.index('"')
                out.append(Tok("str", text[q + 1 : len(text) - q], line))
            elif kind in ("comment", "char", "ident", "op"):
                out.append(Tok(kind, text, line))
            line += text.count("\n")
        _tokens[rel] = out
    return [t for t in _tokens[rel] if comments or t.kind != "comment"]


def find_seq(toks, seq, start=0):
    """Index of the first run of tokens whose texts are `seq`, or -1."""
    n = len(seq)
    for i in range(start, len(toks) - n + 1):
        if all(toks[i + k].text == s for k, s in enumerate(seq)):
            return i
    return -1


def match_arms(rel, scrutinee):
    """The top-level arms of `match <scrutinee> {` in a file, as dicts:
    `names` (string literals in the pattern), `guard` (the `if` guard's text, or ''),
    `catch_all` (the pattern is `_` or a binding)."""
    toks = tokens(rel)
    seq = ["match", *scrutinee, "{"]
    i = find_seq(toks, seq)
    if i < 0:
        raise AuditError(f"cannot find `match {' '.join(scrutinee)} {{` in {rel}")
    i += len(seq) - 1
    arms, pat, depth, in_body = [], [], 0, False
    for j in range(i, len(toks)):
        t = toks[j]
        if t.kind == "op" and t.text in ")]}":
            depth -= 1
            if depth == 0:
                return arms
            nxt = toks[j + 1].text if j + 1 < len(toks) else ""
            # A block-like body (`=> { ... }`) needs no comma; it ends at its brace.
            if depth == 1 and in_body and t.text == "}" and nxt not in ("else", ".", "?", ","):
                in_body = False
            continue
        if t.kind == "op" and t.text in "([{":
            depth += 1
            continue
        if depth == 1 and t.kind == "op" and t.text == "=>":
            arms.append(split_arm(pat))
            pat, in_body = [], True
        elif depth == 1 and t.kind == "op" and t.text == "," and in_body:
            in_body = False
        elif not in_body:
            pat.append(t)
    raise AuditError(f"unterminated `match {' '.join(scrutinee)}` in {rel}")


def split_arm(pat):
    cut = next((k for k, t in enumerate(pat) if t.kind == "ident" and t.text == "if"), len(pat))
    head, guard = pat[:cut], pat[cut + 1 :]
    return {
        "names": [t.text for t in head if t.kind == "str"],
        "guard": " ".join(t.text for t in guard),
        "catch_all": len(head) == 1 and head[0].kind == "ident",
    }


def call_args(toks, callee):
    """(first argument token, line) of every call `callee(...)`; callee is a token list."""
    seq = [*callee, "("]
    out, i = [], find_seq(toks, seq)
    while i >= 0:
        out.append(toks[i + len(seq)])
        i = find_seq(toks, seq, i + 1)
    return out


# ---------------------------------------------------------------------------------------
# Markdown helpers.


def strip_fences(md):
    """The text with fenced code blocks blanked out (line count kept)."""
    out, fenced = [], False
    for line in md.split("\n"):
        if line.lstrip().startswith("```"):
            fenced = not fenced
            out.append("")
        else:
            out.append("" if fenced else line)
    return "\n".join(out)


def fenced_blocks(md):
    return re.findall(r"^```[^\n]*\n(.*?)^```", md, re.M | re.S)


def section(md, title_re, rel):
    """The body of the first heading matching `title_re`, up to the next heading of the
    same or a higher level (headings inside code blocks do not count)."""
    lines, fenced, start, level = md.split("\n"), False, None, 0
    for k, line in enumerate(lines):
        if line.lstrip().startswith("```"):
            fenced = not fenced
        m = None if fenced else re.match(r"^(#+)\s+(.*?)\s*$", line)
        if not m:
            continue
        if start is not None and len(m[1]) <= level:
            return "\n".join(lines[start:k])
        if start is None and re.search(title_re, m[2]):
            start, level = k + 1, len(m[1])
    if start is None:
        raise AuditError(f"cannot find a section matching /{title_re}/ in {rel}")
    return "\n".join(lines[start:])


def ticks(text):
    """Inline code spans (call on fence-stripped text)."""
    return re.findall(r"`([^`]+)`", text)


def cells(row):
    """The cells of a table row; `|` inside code spans does not split."""
    out, cur, code = [], "", False
    for ch in row.strip().strip("|"):
        if ch == "`":
            code = not code
        if ch == "|" and not code:
            out.append(cur)
            cur = ""
        else:
            cur += ch
    return out + [cur]


def table_rows(text):
    """(header cells, body cells) for every body row of every table in `text`."""
    lines, out, header = text.split("\n"), [], None
    for k, line in enumerate(lines):
        if not line.strip().startswith("|"):
            header = None
            continue
        row = cells(line)
        if all(re.fullmatch(r"\s*:?-+:?\s*", c) for c in row):
            continue
        nxt = lines[k + 1] if k + 1 < len(lines) else ""
        if header is None and re.fullmatch(r"\s*\|[\s:|-]+\|?\s*", nxt):
            header = row
        else:
            out.append((header or [], row))
    return out


# ---------------------------------------------------------------------------------------
# Code side: one small parser per kind of name.


@functools.cache
def code_settings():
    """Setting names in settings.rs, in order (`SettingSpec { name: "..." ...`)."""
    toks = tokens(SETTINGS_RS)
    names, i = [], find_seq(toks, ["SettingSpec", "{", "name", ":"])
    while i >= 0:
        names.append(toks[i + 4].text)
        i = find_seq(toks, ["SettingSpec", "{", "name", ":"], i + 1)
    if not names:
        raise AuditError(f"no `SettingSpec {{ name: ... }}` entries in {SETTINGS_RS}")
    return names


@functools.cache
def extra_settings():
    """Ermine's own setting names: the keys of `EXTRA = {...}` in gen-settings.py."""
    for node in ast.parse(read(GEN_SETTINGS)).body:
        if isinstance(node, ast.Assign) and any(
            isinstance(t, ast.Name) and t.id == "EXTRA" for t in node.targets
        ):
            return [ast.literal_eval(k) for k in node.value.keys]
    raise AuditError(f"no `EXTRA = {{...}}` in {GEN_SETTINGS}")


@functools.cache
def code_commands():
    """Commands in `builtin_commands()` with their args. A command or argument is
    Ermine-only when it lies between a `// Ermine-only: ...` comment and the next
    `// Ermine-only end.`; regions do not nest."""
    toks = tokens(COMMANDS_RS, comments=True)
    end = find_seq(toks, ["mod", "tests"])
    toks = toks[: end if end >= 0 else len(toks)]
    commands, problems, region, cur = {}, [], None, None
    for i, t in enumerate(toks):
        if t.kind == "comment":
            if re.match(r"//\s*Ermine-only end\b", t.text):
                if region is None:
                    problems.append(f"{COMMANDS_RS}:{t.line}: `Ermine-only end` without a begin")
                region = None
            elif re.match(r"//\s*Ermine-only:", t.text):
                if region is not None:
                    problems.append(
                        f"{COMMANDS_RS}:{t.line}: `// Ermine-only:` inside the region "
                        f"opened at line {region}; end that one first"
                    )
                region = t.line
            continue
        nxt = [u for u in toks[i : i + 12] if u.kind != "comment"]
        texts = [u.text for u in nxt] + [""] * 5
        if len(nxt) < 5:
            continue
        if texts[:4] == ["CommandSpec", "::", "new", "("] and nxt[4].kind == "str":
            cur = nxt[4].text
            commands[cur] = {"ermine": region is not None, "args": {}}
        elif texts[:2] == ["ArgSpec", "::"] and texts[3] == "(" and nxt[4].kind == "str":
            kind, name = texts[2], nxt[4].text
            short = next((u.text[1:-1] for u in nxt[5:9] if u.kind == "char"), None)
            if cur is None:
                raise AuditError(f"{COMMANDS_RS}:{t.line}: ArgSpec before any CommandSpec")
            commands[cur]["args"][name] = {
                "kind": kind,
                "short": short,
                "ermine": region is not None and not commands[cur]["ermine"],
            }
    if region is not None:
        problems.append(f"{COMMANDS_RS}:{region}: `// Ermine-only:` region never ends")
    if not commands:
        raise AuditError(f"no `CommandSpec::new` in {COMMANDS_RS}")
    return commands, problems


@functools.cache
def code_removed():
    """The names 1.0.0 removed, from `REMOVED` in removed.rs, as {name: (kind, new)}: each
    entry is `(Kind::Setting|Kind::Command, name, replacement, note)`; kind is `setting` or
    `command`, `new` the replacement (a setting or command line), None when it is empty."""
    toks = tokens(REMOVED_RS)
    i = find_seq(toks, ["const", "REMOVED"])
    j = find_seq(toks, ["=", "&", "["], i) if i >= 0 else -1
    if j < 0:
        raise AuditError(f"no `REMOVED: &[...]` table in {REMOVED_RS}")
    out, entry, depth = {}, [], 0
    for t in toks[j + 2 :]:
        if t.kind == "op" and t.text in ("(", "["):
            depth += 1
            entry = []
        elif t.kind == "op" and t.text in (")", "]"):
            depth -= 1
            if t.text == ")":
                kinds = [x.text for x in entry if x.kind == "ident" and x.text != "Kind"]
                strs = [x.text for x in entry if x.kind == "str"]
                if kinds[:1] not in (["Setting"], ["Command"]) or len(strs) != 3:
                    line = entry[0].line if entry else t.line
                    raise AuditError(
                        f"{REMOVED_RS}:{line}: a REMOVED entry is not "
                        "`(Kind::Setting|Kind::Command, name, replacement, note)`"
                    )
                out[strs[0]] = (kinds[0].lower(), strs[1] or None)
                entry = []
            if depth == 0:
                break
        elif t.kind in ("ident", "str"):
            entry.append(t)
    if not out:
        raise AuditError(f"`REMOVED` in {REMOVED_RS} is empty")
    return out


@functools.cache
def code_unsupported():
    """`(setting, value)` pairs of `UNSUPPORTED_VALUES` in config.rs (3-string tuples; the
    third is the refusal's sentence)."""
    toks = tokens(CONFIG_RS)
    i = find_seq(toks, ["const", "UNSUPPORTED_VALUES"])
    if i < 0:
        raise AuditError(f"no `UNSUPPORTED_VALUES` table in {CONFIG_RS}")
    j = find_seq(toks, ["=", "&", "["], i)
    out, entry, depth = [], [], 0
    for t in toks[j + 2 :]:
        if t.kind == "op" and t.text in ("(", "["):
            depth += 1
            entry = []
        elif t.kind == "op" and t.text in (")", "]"):
            depth -= 1
            if len(entry) >= 2:
                out.append((entry[0], entry[1]))
            entry = []
            if depth < 0 or (depth == 0 and t.text == "]"):
                break
        elif t.kind == "str":
            entry.append(t.text)
    return out


@functools.cache
def code_rpc_methods():
    """Method names: the string patterns of `match req.method.as_str()` in shell/rpc.rs."""
    arms = match_arms(RPC_RS, ["req", ".", "method", ".", "as_str", "(", ")"])
    return {n for a in arms for n in a["names"]}


@functools.cache
def code_rpc_events():
    """Event types: the literal first argument of every `rpc_emit(` outside its own `fn`."""
    events, problems = {}, []
    for rel in rust_files(APP_SRC):
        toks = tokens(rel)
        for k, t in enumerate(toks):
            if t.text != "rpc_emit" or k + 1 >= len(toks) or toks[k + 1].text != "(":
                continue
            if k > 0 and toks[k - 1].text == "fn":
                continue
            arg = toks[k + 2]
            if arg.kind == "str":
                events.setdefault(arg.text, f"{rel}:{arg.line}")
            else:
                problems.append(f"{rel}:{t.line}: rpc_emit with a non-literal event type")
    return events, problems


@functools.cache
def code_rpc_outgoing():
    """Methods the browser sends to clients (`Request::new(id, "command.invoke", ..)`,
    `Request::notification("event", ..)`): the first string literal of each call."""
    toks, out = tokens(RPC_RS), set()
    for ctor in ("new", "notification"):
        i = find_seq(toks, ["Request", "::", ctor, "("])
        while i >= 0:
            arg = next((t for t in toks[i + 4 : i + 12] if t.kind == "str"), None)
            if arg:
                out.add(arg.text)
            i = find_seq(toks, ["Request", "::", ctor, "("], i + 1)
    return out


@functools.cache
def code_rpc_calls():
    """Methods the Rust clients call with a literal name (`.call("tab.list", ...)`)."""
    out = {}
    for rel in rust_files(*CLIENT_DIRS):
        for name in ("call", "notify"):
            for arg in call_args(tokens(rel), [".", name]):
                if arg.kind == "str":
                    out.setdefault(arg.text, f"{rel}:{arg.line}")
    return out


@functools.cache
def code_cli():
    """ermine-cli: subcommands (arms of `match what` in `dispatch`, plus `what == "x"`
    shortcuts), whether `:COMMAND` (a `starts_with(':')` guard) and `URL...` (a catch-all
    arm) are handled, the global options (arms of `match a.as_str()`), and the subcommands
    the USAGE text lists."""
    arms = match_arms(CLI_RS, ["what"])
    subs = {n for a in arms for n in a["names"]}
    toks = tokens(CLI_RS)
    i = find_seq(toks, ["what", "=="])
    while i >= 0:
        if toks[i + 2].kind == "str":
            subs.add(toks[i + 2].text)
        i = find_seq(toks, ["what", "=="], i + 1)
    if any("starts_with" in a["guard"] and "':'" in a["guard"] for a in arms):
        subs.add(":COMMAND")
    if any(a["catch_all"] and not a["guard"] for a in arms):
        subs.add("URL...")
    options = {n for a in match_arms(CLI_RS, ["a", ".", "as_str", "(", ")"]) for n in a["names"]}
    usage = next(
        (
            toks[k + 6].text
            for k in range(len(toks) - 6)
            if [t.text for t in toks[k : k + 6]] == ["const", "USAGE", ":", "&", "str", "="]
        ),
        None,
    )
    if usage is None:
        raise AuditError(f"no `const USAGE: &str` in {CLI_RS}")
    return subs, options, usage_subcommands(usage)


def usage_subcommands(usage):
    """Subcommands in a usage text: the first word of each `|` alternative in the left
    column of lines indented by two spaces, `:X` as `:COMMAND`, `URL...` kept."""
    out = set()
    for line in usage.split("\n"):
        m = re.match(r"^  (\S.*?)(?:\s{2,}|$)", line)
        if not m or m[1].startswith("-"):
            continue
        for alt in re.split(r"\s+\|\s+", m[1]):
            word = alt.split()[0]
            out.add(":COMMAND" if word.startswith(":") else word)
    return out


def code_app_flags():
    """`ermine`'s own flags: string patterns of `match std::env::args().nth(1).as_deref()`
    plus every `a == "-x"` test in main.rs, and the flags its `--help` text lists."""
    scrutinee = "std :: env :: args ( ) . nth ( 1 ) . as_deref ( )".split()
    flags = {n for a in match_arms(MAIN_RS, scrutinee) for n in a["names"]}
    toks = tokens(MAIN_RS)
    for k in range(len(toks) - 2):
        if [t.text for t in toks[k : k + 2]] == ["a", "=="] and toks[k + 2].kind == "str":
            flags.add(toks[k + 2].text)
    usage = next((t.text for t in toks if t.kind == "str" and "usage: ermine" in t.text), None)
    if usage is None:
        raise AuditError(f"no `usage: ermine` help text in {MAIN_RS}")
    helped = set()
    for line in usage.split("\n"):
        m = re.match(r"^  (-\S.*?)(?:\s{2,}|$)", line)
        if m:
            helped.update(f.strip() for f in m[1].split(","))
        # A subcommand (`  store VERB ...`): its first word.
        m = re.match(r"^  ([a-z][\w-]*)\s", line)
        if m:
            helped.add(m[1])
    return flags, helped


@functools.cache
def code_pages():
    """`ermine://` page names: the string patterns of `match head` in pages.rs ('' is the
    bare `ermine://`)."""
    return {n for a in match_arms(PAGES_RS, ["head"]) for n in a["names"] if n}


@functools.cache
def code_env_reads():
    """{VAR: first place} for every `env::var("VAR")`/`env::var_os("VAR")`, or with a
    `const` holding the name, in the app, the RPC crate and the CLI."""
    reads, consts = {}, {}
    files = list(rust_files(*ENV_DIRS))
    for rel in files:
        toks = tokens(rel)
        for k in range(len(toks) - 6):
            # `const NAME: &str = "VALUE";`
            texts = [t.text for t in toks[k : k + 6]]
            if texts[0] == "const" and texts[2:] == [":", "&", "str", "="]:
                if toks[k + 6].kind == "str":
                    consts[toks[k + 1].text] = toks[k + 6].text
    for rel in files:
        toks = tokens(rel)
        for fn in ("var", "var_os"):
            for arg in call_args(toks, ["env", "::", fn]):
                name = arg.text if arg.kind == "str" else consts.get(arg.text)
                if name:
                    reads.setdefault(name, f"{rel}:{arg.line}")
    return reads


def code_string_literals(dirs):
    return {t.text for rel in rust_files(*dirs) for t in tokens(rel) if t.kind == "str"}


# ---------------------------------------------------------------------------------------
# The checks. Each returns a list of difference strings; `found` collects what --verbose
# prints.

found = {}
DOTTED = re.compile(r"(?<![\w./$<@:-])([a-z_][a-z0-9_]*(?:\.[a-z0-9_]+)+)(?![\w.(*/-])")
FILE_EXT = re.compile(r"\.(toml|md|py|js|ts|json|log|rs|sqlite|sock|dat|yml|yaml|sh|html|com|org)$")


def check_settings(docs, rpc):
    out = []
    settings, extra = code_settings(), extra_settings()
    names = set(settings)
    found["settings in settings.rs"] = [f"{len(settings)} names"]
    found["Ermine's own settings (EXTRA)"] = extra
    for n in extra:
        if n not in names:
            out.append(f"EXTRA setting `{n}` is not in settings.rs (rerun tools/gen-settings.py)")
    tail = settings[settings.index(extra[0]) :] if extra and extra[0] in names else []
    for n in tail:
        if n not in extra:
            out.append(f"settings.rs has `{n}` among Ermine's settings but EXTRA does not")
    table = {
        t for _, row in table_rows(section(docs, r"^Settings$", INTERFACES)) for t in ticks(row[0])
    }
    for n in sorted(set(extra) - table):
        out.append(f"Ermine setting `{n}` is missing from INTERFACES.md's settings table")
    for n in sorted(table - set(extra)):
        what = "a qutebrowser setting" if n in names else "not a setting"
        out.append(f"INTERFACES.md's table of Ermine's settings lists `{n}`, {what}")
    # Dotted names in either doc that look like settings must be settings (or a removed
    # name, an RPC method or event; file names are skipped).
    sections = {n.split(".")[0] for n in settings if "." in n}
    other = (
        set(code_removed())
        | code_rpc_methods()
        | set(code_rpc_events()[0])
        | code_rpc_outgoing()
    )
    namespaces = {n.split(".")[0] for n in other}
    mentioned = set()
    for rel, md in ((INTERFACES, docs), (RPC_DOC, rpc)):
        for span in ticks(strip_fences(md)):
            for n in DOTTED.findall(span):
                if n in names:
                    mentioned.add(n)
                elif n in other or FILE_EXT.search(n):
                    continue
                elif n.split(".")[0] in sections | namespaces:
                    out.append(f"{rel} names `{n}`: not a setting, RPC method or event")
    found["settings named in the docs"] = sorted(mentioned)
    return out


def check_commands(docs):
    """Code spans in INTERFACES.md's Commands section: a span whose first word is a command
    names it (`pane-close [-f]` also names the flag); a `:name` or a hyphenated word
    outside parentheses must be a command; a span starting with `-` is a flag of the last
    command named. Single words that are not commands (session keys, hint targets) and
    words inside parentheses (argument values) are prose."""
    commands, problems = code_commands()
    out = list(problems)
    ermine = sorted(n for n, c in commands.items() if c["ermine"])
    ermine_args = sorted(
        (n, a) for n, c in commands.items() for a, s in c["args"].items() if s["ermine"]
    )
    found["commands in commands.rs"] = [f"{len(commands)} names"]
    found["Ermine-only commands"] = ermine
    found["Ermine-only arguments"] = [f":{n} --{a}" for n, a in ermine_args]
    text = strip_fences(section(docs, r"^Commands$", INTERFACES))
    named, flags = set(), set()
    for para in re.split(r"\n\s*\n", text):
        cur, depth = None, 0
        pieces = re.split(r"`([^`]*)`", para)  # prose, code, prose, code, ..., prose
        for k, piece in enumerate(pieces):
            if k % 2 == 0:
                depth += piece.count("(") - piece.count(")")
                continue
            words = piece.split()
            first = words[0] if words else ""
            if first.startswith("-"):
                flags.update((cur, w.strip("[]")) for w in words if cur and w.startswith("-"))
            elif first.lstrip(":") in commands:
                cur = first.lstrip(":")
                named.add(cur)
                spec_flags = [w.strip("[]") for w in words[1:] if w.lstrip("[").startswith("-")]
                flags.update((cur, f) for f in spec_flags)
            elif first.startswith(":") or (
                depth == 0 and re.fullmatch(r"[a-z][a-z0-9]*(-[a-z0-9]+)+", first)
            ):
                out.append(f"INTERFACES.md names the command `{first}`, which commands.rs lacks")
    found["commands named in INTERFACES.md"] = sorted(named)
    if not problems:  # with broken markers the Ermine-only set means nothing
        for n in ermine:
            if n not in named:
                out.append(f"Ermine-only command `{n}` is not in INTERFACES.md's Commands section")
    documented = set()
    for cmd, flag in sorted(flags):
        args = commands[cmd]["args"]
        longs = [p[2:] for p in flag.split("/") if p.startswith("--")]
        shorts = [p[1:] for p in flag.split("/") if re.fullmatch(r"-\w", p)]
        for long in longs:
            documented.add((cmd, long))
            if long not in args:
                out.append(f"INTERFACES.md names `{flag}` for `{cmd}`, which has no `{long}`")
            elif shorts and args[long]["short"] not in shorts:
                short = args[long]["short"]
                out.append(f"INTERFACES.md gives `{flag}` for `{cmd}`; its short form is -{short}")
        if not longs and not any(a["short"] in shorts for a in args.values()):
            out.append(f"INTERFACES.md names `{flag}` for `{cmd}`, which has no such flag")
    for cmd, arg in ermine_args if not problems else []:
        kind = commands[cmd]["args"][arg]["kind"]
        if kind in ("flag", "option") and (cmd, arg) not in documented:
            out.append(f"Ermine-only `{cmd} --{arg}` is not in INTERFACES.md's Commands section")
    return out


def check_rpc(docs, rpc):
    out = []
    methods = code_rpc_methods()
    events, problems = code_rpc_events()
    out += problems
    found["RPC methods (dispatcher)"] = sorted(methods)
    found["RPC events (rpc_emit)"] = sorted(events)
    doc_methods = {
        t for _, r in table_rows(section(rpc, r"^Methods$", RPC_DOC)) for t in ticks(r[0])
    }
    doc_events = {t for _, r in table_rows(section(rpc, r"^Events$", RPC_DOC)) for t in ticks(r[0])}
    for n in sorted(doc_methods - methods):
        out.append(f"RPC.md documents the method `{n}`; the dispatcher has no such arm")
    for n in sorted(methods - doc_methods):
        out.append(f"the dispatcher handles `{n}`; RPC.md's method table does not list it")
    for n in sorted(set(doc_events) - set(events)):
        out.append(f"RPC.md documents the event `{n}`; nothing emits it")
    for n in sorted(set(events) - doc_events):
        out.append(f"`{n}` is emitted ({events[n]}); RPC.md's event table does not list it")
    outgoing = code_rpc_outgoing()
    found["RPC requests to clients"] = sorted(outgoing)
    for n in sorted(outgoing):
        if f"`{n}`" not in rpc and f'"method":"{n}"' not in rpc:
            out.append(f"the browser sends clients `{n}`; RPC.md does not document it")
    for n, where in sorted(code_rpc_calls().items()):
        if n not in methods:
            out.append(f"{where} calls the RPC method `{n}`, which the dispatcher lacks")
    # INTERFACES.md promises the namespaces: every method must fall under one.
    bullet = re.search(r"namespaces(.*?)(?=\n\s*-\s|\Z)", section(docs, r"^RPC$", INTERFACES), re.S)
    if not bullet:
        raise AuditError(f"no namespace list in {INTERFACES}'s RPC section")
    listed = ticks(bullet[1])
    spaces = {t[:-2] for t in listed if t.endswith(".*")}
    bare = {t for t in listed if not t.endswith(".*")}
    for m in sorted(methods):
        if m not in bare and m.split(".")[0] not in spaces:
            out.append(f"INTERFACES.md's RPC namespace list does not cover the method `{m}`")
    for s in sorted(spaces):
        if not any(m.startswith(s + ".") for m in methods):
            out.append(f"INTERFACES.md lists the RPC namespace `{s}.*`; no method uses it")
    for b in sorted(bare - methods):
        out.append(f"INTERFACES.md lists the RPC method `{b}`; the dispatcher lacks it")
    return out


def check_cli(docs, rpc):
    out = []
    subs, options, usage = code_cli()
    found["ermine-cli subcommands"] = sorted(subs)
    found["ermine-cli options"] = sorted(options)
    para = re.search(
        r"`ermine-cli`:(.*?)(?:\n\s*\n|\Z)", strip_fences(section(docs, r"^RPC$", INTERFACES)), re.S
    )
    if not para:
        raise AuditError(f"no `ermine-cli`: paragraph in {INTERFACES}'s RPC section")
    inner = re.search(r"--help`\s*\((.*?)\)", para[1], re.S)
    documented = {t for t in ticks(inner[1])} if inner else set()
    doc_options = {
        p
        for t in ticks(para[1][inner.end() if inner else 0 :])
        if t.startswith("-")
        for p in t.split("/")
    }
    block = next(
        (b for b in fenced_blocks(section(rpc, r"^ermine-cli$", RPC_DOC)) if "ermine-cli" in b), ""
    )
    rpc_subs = set()
    for line in block.split("\n"):
        m = re.match(r"\s*ermine-cli\s+(.*?)\s*(?:#.*)?$", line)
        for alt in re.split(r"\s+\|\s+", m[1]) if m else []:
            word = alt.split()[0]
            rpc_subs.add(
                ":COMMAND" if word.startswith(":") else "URL..." if "://" in word else word
            )
    for where, names in ((INTERFACES, documented), (RPC_DOC, rpc_subs), (f"{CLI_RS} USAGE", usage)):
        for n in sorted(names - subs):
            out.append(
                f"{where} documents the ermine-cli subcommand `{n}`, which it does not handle"
            )
        for n in sorted(subs - names):
            out.append(f"ermine-cli handles `{n}`; {where} does not document it")
    for o in sorted(doc_options - options):
        out.append(f"INTERFACES.md documents the ermine-cli option `{o}`, which it does not handle")
    return out


def check_env(docs):
    out = []
    reads = code_env_reads()
    text = section(docs, r"^Command line and environment$", INTERFACES)
    promised = {t for _, r in table_rows(text) for t in ticks(r[0])}
    m = re.search(r"Not promised:(.*?)(?:\n\s*\n|\Z)", strip_fences(text), re.S)
    unpromised = {t for t in ticks(m[1]) if re.fullmatch(r"[A-Z][A-Z0-9_]*", t)} if m else set()
    found["ERMINE_* variables read"] = [
        f"{n} ({w})" for n, w in sorted(reads.items()) if n.startswith("ERMINE_")
    ]
    found["variables promised"] = sorted(promised)
    found["variables not promised"] = sorted(unpromised)
    for n in sorted(promised - set(reads)):
        out.append(f"INTERFACES.md promises `{n}`; no env::var/var_os reads it")
    for n in sorted(promised & unpromised):
        out.append(f"INTERFACES.md lists `{n}` as both promised and not promised")
    for n in sorted(n for n in promised if n.startswith("ERMINE_TEST_")):
        out.append(f"`{n}` is a test knob; INTERFACES.md must not promise it")
    for n in sorted(n for n in reads if n.startswith("ERMINE_")):
        if n not in promised | unpromised:
            out.append(
                f"`{n}` is read ({reads[n]}); INTERFACES.md neither promises it nor lists "
                "it as not promised"
            )
    for n in sorted(n for n in unpromised if n.startswith("ERMINE_") and n not in reads):
        out.append(f"INTERFACES.md lists `{n}` as not promised; nothing reads it")
    # Any other ERMINE_* name the doc mentions (e.g. set for userscripts) must be in the code.
    literals = code_string_literals(ENV_DIRS)
    for n in sorted(
        {t for t in ticks(strip_fences(docs)) if re.fullmatch(r"ERMINE_[A-Z0-9_]+", t)}
    ):
        if n not in literals:
            out.append(f"INTERFACES.md mentions `{n}`; the code never names it")
    return out


def check_removed(docs):
    """INTERFACES.md's "Removed in 1.0.0" section lists exactly what `REMOVED` in
    removed.rs knows: each name is the first code span of a table row that also names its
    replacement, and every row names something removed. In the code, a removed name is no
    longer a setting or command, and its replacement is one."""
    out = []
    names, settings = code_removed(), set(code_settings())
    commands = code_commands()[0]
    found["removed in 1.0.0"] = [f"{o} -> {n}" if n else o for o, (_, n) in sorted(names.items())]
    for old, (kind, new) in sorted(names.items()):
        if kind == "setting":
            if old in settings:
                out.append(f"removed.rs lists `{old}` as removed; it is still a setting")
            if new is not None and new not in settings:
                out.append(f"removed.rs replaces `{old}` with `{new}`, which is not a setting")
        else:
            if old in commands:
                out.append(f"removed.rs lists `{old}` as removed; it is still a command")
            if new and new.split()[0] not in commands:
                out.append(f"removed.rs replaces `{old}` with `{new}`, which is not a command")
    text = strip_fences(section(docs, r"^Removed in 1\.0\.0$", INTERFACES))
    rows = {}
    for _, row in table_rows(text):
        first = ticks(row[0]) if row else []
        if first:
            rows[first[0]] = " ".join(row[1:])
    for old, (_, new) in sorted(names.items()):
        if old not in rows:
            out.append(f"`{old}` (removed.rs) is missing from INTERFACES.md's Removed in 1.0.0")
        elif new and new not in ticks(rows[old]):
            out.append(f"INTERFACES.md does not name `{new}` as what replaces `{old}`")
    for first in sorted(set(rows) - set(names)):
        out.append(f"INTERFACES.md lists `{first}` as removed in 1.0.0; removed.rs does not")
    return out


def check_app_flags(docs):
    out = []
    flags, helped = code_app_flags()
    found["ermine flags"] = sorted(flags)
    block = "\n".join(
        fenced_blocks(section(docs, r"^Command line and environment$", INTERFACES))
    )
    documented = set()
    for line in block.split("\n"):
        if line.strip().startswith("ermine"):
            # A subcommand (`ermine store export FILE [--json]`) documents `store`; its
            # own flags are the subcommand's, not `ermine`'s.
            m = re.match(r"ermine ([a-z][\w-]*)\b", line.strip())
            if m:
                documented.add(m[1])
            else:
                documented.update(re.findall(r"(?<![\w-])--?[A-Za-z][\w-]*", line))
    for where, names in ((INTERFACES, documented), (f"{MAIN_RS} --help", helped)):
        for n in sorted(names - flags):
            out.append(f"{where} documents the ermine flag `{n}`, which main.rs does not handle")
        for n in sorted(flags - names):
            out.append(f"ermine handles `{n}`; {where} does not document it")
    return out


def check_pages(docs):
    out = []
    pages = code_pages()
    found["ermine:// pages"] = sorted(pages)
    text = strip_fences(section(docs, r"^Pages$", INTERFACES))
    documented = {t for t in ticks(text) if re.fullmatch(r"[a-z][a-z0-9-]*", t)}
    for n in sorted(documented - pages):
        out.append(f"INTERFACES.md lists `ermine://{n}`; pages.rs has no such page")
    for n in sorted(pages - documented):
        out.append(
            f"pages.rs serves `ermine://{n}`; INTERFACES.md's Pages section does not list it"
        )
    return out


def check_unsupported(docs):
    out = []
    pairs, settings = code_unsupported(), set(code_settings())
    found["unsupported values"] = [f"{n}={v}" for n, v in pairs]
    paragraphs = re.split(r"\n\s*\n", strip_fences(docs))
    for name, value in pairs:
        if name not in settings:
            out.append(f"config.rs refuses a value of `{name}`, which is not a setting")
        elif not any(name in ticks(p) and value in ticks(p) for p in paragraphs):
            out.append(
                f"config.rs refuses `{name}` = `{value}`; no paragraph of INTERFACES.md says so"
            )
    return out


def main():
    verbose = "--verbose" in sys.argv[1:] or "-v" in sys.argv[1:]
    unknown = [a for a in sys.argv[1:] if a not in ("--verbose", "-v")]
    if unknown:
        print(f"usage: {sys.argv[0]} [--verbose]", file=sys.stderr)
        return 2
    start = time.monotonic()
    try:
        docs, rpc = read(INTERFACES), read(RPC_DOC)
        results = [
            ("1 settings", check_settings(docs, rpc)),
            ("2 commands", check_commands(docs)),
            ("3 rpc", check_rpc(docs, rpc)),
            ("4 ermine-cli", check_cli(docs, rpc)),
            ("5 environment", check_env(docs)),
            ("6 removed names", check_removed(docs)),
            ("7 pages", check_pages(docs)),
            ("8 unsupported values", check_unsupported(docs)),
            ("9 ermine flags", check_app_flags(docs)),
        ]
    except AuditError as e:
        print(f"check-interfaces: {e}", file=sys.stderr)
        return 2
    if verbose:
        for what, items in found.items():
            print(f"{what} ({len(items)}):")
            wrapped = textwrap.fill(", ".join(items), 92, break_on_hyphens=False)
            print(textwrap.indent(wrapped, "  "))
        print()
    total = sum(len(r) for _, r in results)
    for name, problems in results:
        if problems:
            print(f"{name}:")
            for p in problems:
                print(f"  - {p}")
    elapsed = time.monotonic() - start
    if total:
        print(f"\n{total} difference(s) between the docs and the code ({elapsed:.2f} s).")
        return 1
    print(f"docs/INTERFACES.md and docs/RPC.md match the code ({elapsed:.2f} s).")
    return 0


if __name__ == "__main__":
    sys.exit(main())
