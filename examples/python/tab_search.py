#!/usr/bin/env python3
"""Ermine example (Python): `:tab-search [text]` focuses the first tab whose title or URL
contains the text (asks for it when omitted), `:tab-dedupe` closes tabs that repeat a URL.

Run it from `startup = ["python3 ~/path/tab_search.py"]` in config.toml, or by hand while
Ermine runs. Needs sdks/python/ermine.py on the path (or installed as ermine-sdk).
"""
import os
import sys

sys.path.insert(0, os.environ.get("ERMINE_SDK", os.path.join(os.path.dirname(__file__), "..", "..", "sdks", "python")))
import ermine  # noqa: E402

e = ermine.connect()


@e.command("tab-search", desc="Focus the first tab whose title or URL contains the text",
           args=[{"name": "text", "kind": "optional"}], maxsplit=0)
def tab_search(inv):
    text = inv.args[0] if inv.args else e.ask("text", "Search tabs for:")
    needle = text.lower()
    for tab in e.tabs():
        if needle in tab["title"].lower() or needle in tab["url"].lower():
            e.focus(id=tab["id"])
            return f"tab {tab['index']}: {tab['title'] or tab['url']}"
    return [{"level": "error", "text": f"no tab matches {text!r}"}]


@e.command("tab-dedupe", desc="Close tabs that repeat an earlier tab's URL")
def tab_dedupe(inv):
    seen, closed = set(), 0
    for tab in e.tabs():
        if tab["url"] in seen:
            e.close_tab(id=tab["id"])
            closed += 1
        else:
            seen.add(tab["url"])
    return f"closed {closed} duplicate tab(s)"


e.bind(",/", "tab-search")
e.wait()
