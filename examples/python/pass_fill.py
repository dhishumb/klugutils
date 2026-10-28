#!/usr/bin/env python3
"""Ermine example (Python): `:pass [-u]` fills the login form from `pass` (the standard
Unix password manager), in the spirit of qutebrowser's qute-pass userscript.

Entries whose path contains the current host are offered (a choice prompt when there are
several); the first line of `pass show` is the password, a `user:`/`username:`/`login:`
line (or the entry's basename) the username. `-u` fills only the username. Fields are
filled by JavaScript: the first password input and the text input before it.
"""
import os
import subprocess
import sys

sys.path.insert(0, os.environ.get("ERMINE_SDK", os.path.join(os.path.dirname(__file__), "..", "..", "sdks", "python")))
import ermine  # noqa: E402

STORE = os.environ.get("PASSWORD_STORE_DIR", os.path.expanduser("~/.password-store"))

FILL_JS = """
(function (user, pw) {
  function set(el, v) {
    if (!el) return false;
    el.focus();
    el.value = v;
    el.dispatchEvent(new Event('input', {bubbles: true}));
    el.dispatchEvent(new Event('change', {bubbles: true}));
    return true;
  }
  var pwField = document.querySelector('input[type=password]');
  var userField = null;
  var inputs = Array.from(document.querySelectorAll('input'));
  if (pwField) {
    var i = inputs.indexOf(pwField);
    for (var j = i - 1; j >= 0; --j) {
      if (['text', 'email', ''].indexOf(inputs[j].type) >= 0 && inputs[j].offsetParent !== null) { userField = inputs[j]; break; }
    }
  } else {
    userField = inputs.find(function (x) { return ['text', 'email'].indexOf(x.type) >= 0 && x.offsetParent !== null; }) || null;
  }
  var done = [];
  if (user !== null && set(userField, user)) done.push('username');
  if (pw !== null && set(pwField, pw)) done.push('password');
  return done;
})(%s, %s)
"""

e = ermine.connect()


def entries_for(host):
    found = []
    for root, _dirs, files in os.walk(STORE):
        for f in files:
            if f.endswith(".gpg"):
                rel = os.path.relpath(os.path.join(root, f[:-4]), STORE)
                if host and host in rel:
                    found.append(rel)
    return sorted(found)


@e.command("pass", desc="Fill the login form from pass",
           args=[{"name": "username-only", "kind": "flag", "short": "u"}])
def pass_fill(inv):
    url = inv.tab.get("url", "")
    host = url.split("://", 1)[-1].split("/", 1)[0].split("@")[-1].split(":")[0]
    host = host[4:] if host.startswith("www.") else host
    candidates = entries_for(host)
    if not candidates:
        return [{"level": "error", "text": f"pass: no entry for {host}"}]
    entry = candidates[0] if len(candidates) == 1 else candidates[e.choose("pass entry:", candidates)]
    out = subprocess.run(["pass", "show", entry], capture_output=True, text=True)
    if out.returncode != 0:
        return [{"level": "error", "text": f"pass show {entry}: {out.stderr.strip()}"}]
    lines = out.stdout.splitlines()
    password = lines[0] if lines else ""
    username = os.path.basename(entry)
    for line in lines[1:]:
        key, _, value = line.partition(":")
        if key.strip().lower() in ("user", "username", "login"):
            username = value.strip()
    import json
    js = FILL_JS % (json.dumps(username), "null" if inv.flag("username-only") else json.dumps(password))
    # The page the command ran on: the current tab's focused pane.
    pane = next((p for p in inv.tab.get("panes", []) if p.get("focused")), None)
    filled = e.eval(js, pane=pane["id"]) if pane else e.eval(js, id=inv.tab.get("id"))
    if not filled:
        return [{"level": "error", "text": "pass: no login fields on this page"}]
    return f"pass: filled {' and '.join(filled)} from {entry}"


e.wait()
