#!/usr/bin/env python3
"""Ermine example (Python): `:tab-search [text]` focuses the first pane whose title or URL
contains the text, with its tab (asks for the text when omitted); `:tab-dedupe` closes
panes that repeat a URL (a tab whose last pane goes closes with it).

Run it from `startup = ["python3 ~/path/tab_search.py"]` in config.toml, or by hand while
Ermine runs. Needs sdks/python/ermine.py on the path (or installed as ermine-sdk).
"""
import os
import sys

sys.path.insert(0, os.environ.get("ERMINE_SDK", os.path.join(os.path.dirname(__file__), "..", "..", "sdks", "python")))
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
