#!/usr/bin/env node
// Ermine example (Node): `:reader` shows the page's main text in a clean new tab (`-p`:
// in a pane next to the page), `:summarize` asks Claude for a summary of it (needs
// ANTHROPIC_API_KEY).
//
// Ermine ships it in its bundle (`plugins/node/`); the starter config.toml (and
// config.example.toml) has the `startup` line with its path. Or run it by hand while
// Ermine runs. It finds the SDK (sdks/node) beside it, or set ERMINE_SDK.

const fs = require("fs");
const path = require("path");
// ERMINE_SDK, else the SDK beside the scripts: plugins/sdks in Ermine's bundle, sdks/ in
// the repository; else an installed ermine-sdk.
const sdk =
  process.env.ERMINE_SDK ||
  [path.join(__dirname, "..", "sdks", "node"), path.join(__dirname, "..", "..", "sdks", "node")].find((d) =>
    fs.existsSync(path.join(d, "index.js")),
  ) ||
  "ermine-sdk";
const { connect } = require(sdk);

// Readability, the small way: the element with the most paragraph text wins.
const EXTRACT_JS = `
(function () {
  function textOf(el) { return (el.innerText || "").trim(); }
  var best = null, bestLen = 0;
  var candidates = document.querySelectorAll("article, main, [role=main], div, section, td");
  candidates.forEach(function (el) {
    var ps = el.querySelectorAll("p");
    var len = 0;
    ps.forEach(function (p) { len += textOf(p).length; });
    if (len > bestLen) { bestLen = len; best = el; }
  });
  var root = best || document.body;
  var paragraphs = [];
  root.querySelectorAll("h1, h2, h3, p, li, pre, blockquote").forEach(function (el) {
    var t = textOf(el);
    if (t.length > 20 || /^H[1-3]$/.test(el.tagName)) paragraphs.push({tag: el.tagName.toLowerCase(), text: t});
  });
  return {title: document.title, url: location.href, paragraphs: paragraphs};
})()`;

function escapeHtml(s) {
  return s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");
}

function page(title, url, body) {
  const html = `<!doctype html><meta charset="utf-8"><title>${escapeHtml(title)}</title>
<style>body{max-width:40em;margin:3em auto;padding:0 1em;font:18px/1.6 Georgia,serif;color:#222;background:#fdfcf8}
h1{font-size:1.6em;line-height:1.2}p.src{color:#888;font-size:.8em}pre{white-space:pre-wrap;font-size:.8em}</style>
<h1>${escapeHtml(title)}</h1><p class="src">${escapeHtml(url)}</p>${body}`;
  return "data:text/html;charset=utf-8," + encodeURIComponent(html);
}

async function summarize(text) {
  const key = process.env.ANTHROPIC_API_KEY;
  if (!key) throw new Error("set ANTHROPIC_API_KEY to summarize");
  const res = await fetch("https://api.anthropic.com/v1/messages", {
    method: "POST",
    headers: { "content-type": "application/json", "x-api-key": key, "anthropic-version": "2023-06-01" },
    body: JSON.stringify({
      model: process.env.ERMINE_SUMMARY_MODEL || "claude-sonnet-5-5",
      max_tokens: 600,
      messages: [{ role: "user", content: `Summarize this page in five short bullet points:\n\n${text.slice(0, 60000)}` }],
    }),
  });
  if (!res.ok) throw new Error(`api: ${res.status} ${await res.text()}`);
  const data = await res.json();
  return data.content.map((c) => c.text || "").join("\n");
}

(async () => {
  const e = await connect();

  // The page the command was run on: the focused pane of the current tab.
  async function extract(inv) {
    const pane = (inv.tab.panes || []).find((p) => p.focused);
    const doc = await e.eval(EXTRACT_JS, pane ? { pane: pane.id } : { id: inv.tab.id });
    if (!doc.paragraphs.length) throw new Error("nothing readable on this page");
    return doc;
  }

  const readerSpec = {
    desc: "Show the page's main text in a clean tab (-p: in a pane next to it)",
    args: [{ name: "pane", kind: "flag", short: "p", desc: "Open it in a pane of this tab" }],
  };
  await e.command("reader", readerSpec, async (inv) => {
    const doc = await extract(inv);
    const body = doc.paragraphs.map((p) => `<${p.tag}>${escapeHtml(p.text)}</${p.tag}>`).join("\n");
    const url = page(doc.title, doc.url, body);
    if (inv.flag("pane")) {
      await e.paneOpen({ url, tab: inv.tab.id });
    } else {
      await e.open(url);
    }
    return `reader: ${doc.paragraphs.length} blocks`;
  });

  await e.command("summarize", { desc: "Summarize the page with Claude (ANTHROPIC_API_KEY)" }, async (inv) => {
    const doc = await extract(inv);
    await e.message("summarizing…");
    const summary = await summarize(doc.paragraphs.map((p) => p.text).join("\n\n"));
    await e.open(page(`Summary: ${doc.title}`, doc.url, `<pre>${escapeHtml(summary)}</pre>`));
    return "summary ready";
  });

  await e.bind(",r", "reader");
  await e.wait();
})().catch((err) => {
  console.error(err.message);
  process.exit(1);
});
