# ermine-sdk (Node)

No dependencies. `npm install /path/to/ermine/sdks/node`, or copy `index.js`.

```js
const { connect } = require("ermine-sdk");

const e = await connect();                  // $ERMINE_RPC_SOCKET or the socket of Ermine's folder
await e.run(":open -t https://example.com"); // any command line; resolves with its messages
console.log(await e.eval("document.title"));
await e.set("tabs.position", "bottom", { temp: true });

await e.command("hello", { args: ["name", { name: "loud", kind: "flag", short: "l" }] },
  (inv) => (inv.flag("loud") ? `HELLO ${inv.args[0]}` : `hello ${inv.args[0]}`));

e.on("tab.url", (data) => console.log("tab", data.id, "now at", data.url));
for (const tab of await e.tabs()) {          // a tab has its own id and one or more panes
  for (const pane of tab.panes) console.log(tab.id, pane.id, pane.url);
}
const pane = await e.paneOpen({ url: "https://example.org" }); // e.paneMove(pane.id, "new")
console.log(await e.eval("location.href", { pane: pane.id }));

await e.bind(",h", "hello you");             // session-only binding
await e.wait();                              // keep serving :hello and events
```

Commands and bindings a script registers disappear when it disconnects. `docs/RPC.md`
lists every method and event.
