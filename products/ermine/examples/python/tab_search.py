#!/usr/bin/env python3
"""Ermine example (Python): `:tab-search [text]` focuses the first pane whose title or URL
contains the text, with its tab (asks for the text when omitted); `:tab-dedupe` closes
panes that repeat a URL (a tab whose last pane goes closes with it).

Ermine ships it in its bundle (`plugins/python/`); the starter config.toml (and
config.example.toml) has the `startup` line with its path. Or run it by hand while Ermine
runs. It finds the SDK (sdks/python/ermine.py) beside it, or set ERMINE_SDK.
"""
import os
import sys

# No __pycache__ next to the SDK: in Ermine's bundle that would change the signed app.
sys.dont_write_bytecode = True
# ERMINE_SDK, else the SDK beside the scripts: plugins/sdks in Ermine's bundle, sdks/ in
# the repository (or an installed ermine-sdk).
_here = os.path.dirname(os.path.abspath(__file__))
sys.path[:0] = [os.environ["ERMINE_SDK"]] if os.environ.get("ERMINE_SDK") else [
    os.path.join(_here, "..", "sdks", "python"),
    os.path.join(_here, "..", "..", "sdks", "python"),
]
import ermine  # noqa: E402

e = ermine.connect()


@e.command("tab-search", desc="Focus the first pane whose title or URL contains the text",
           args=[{"name": "text", "kind": "optional"}], maxsplit=0)
def tab_search(inv):
    text = inv.args[0] if inv.args else e.ask("text", "Search tabs for:")
    needle = text.lower()
    for tab in e.tabs():
        for n, pane in enumerate(tab["panes"], 1):
            if needle in pane["title"].lower() or needle in pane["url"].lower():
                e.pane_focus(pane["id"])
                where = f"tab {tab['index']}" + (f", pane {n}" if tab["pane_count"] > 1 else "")
                return f"{where}: {pane['title'] or pane['url']}"
    return [{"level": "error", "text": f"no tab matches {text!r}"}]


@e.command("tab-dedupe", desc="Close panes that repeat an earlier pane's URL")
def tab_dedupe(inv):
    seen, closed = set(), 0
    for tab in e.tabs():
        for pane in tab["panes"]:
            if pane["url"] in seen:
                e.pane_close(pane["id"])
                closed += 1
            else:
                seen.add(pane["url"])
    return f"closed {closed} duplicate page(s)"


e.bind(",/", "tab-search")
e.wait()
