# ermine-sdk (Python)

Pure standard library. `pip install .` here, or copy `ermine.py` next to your script.

```python
import ermine

e = ermine.connect()                       # $ERMINE_RPC_SOCKET or the socket of Ermine's folder
e.run(":open -t https://example.com")      # any command line; returns its messages
print(e.eval("document.title"))            # JavaScript in the current tab
e.set("tabs.position", "bottom", temp=True)

@e.command("hello", args=["name", {"name": "loud", "kind": "flag", "short": "l"}])
def hello(inv):                            # :hello world -l
    text = f"hello {inv.args[0]}"
    return text.upper() if inv.flag("loud") else text

@e.on("tab.url")
def changed(data):
    print("tab", data["id"], "now at", data["url"])

for tab in e.tabs():                       # a tab has its own id and one or more panes
    for pane in tab["panes"]:
        print(tab["id"], pane["id"], pane["url"])
e.pane_open("https://example.org")         # a pane beside the page; e.pane_move(id, "new")
print(e.eval("location.href", pane=tab["panes"][0]["id"]))  # a page by pane id

e.bind(",h", "hello you")                  # session-only binding
e.wait()                                   # keep serving :hello and events
```

Commands and bindings a script registers disappear when it disconnects. `docs/RPC.md`
lists every method and event.
