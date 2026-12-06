// Runs Ermine's search results extractor (`crates/ermine-app/src/js/serp.js`) on a
// fixture under a small DOM, the way the shell runs it in a hidden page, and prints what
// it returns as JSON:
//
//     node tools/testpages/serp/run.js tools/testpages/serp/google-2026-12.html [--expand] [--ready=loading]
//
// `cargo test -p ermine-core --test serp_js` runs it on every fixture here and checks the
// answers (skipped, and said so, without `node`). `google-2026-12*.html` are sanitised
// copies of a real Google page (their comments say what was kept and removed); the small
// ones are hand-written (consent, CAPTCHA, sign-in, blank, loading, a pending overview).
// A fixture names the address it pretends to be at with
// `<meta name="ermine-test-url" content="...">` (default
// `https://www.google.com/search?q=test`) and may set `document.readyState` with
// `<meta name="ermine-test-ready" content="loading">`; `--ready=STATE` overrides it.
//
// The DOM is the part of the standard the extractor uses (see the header of serp.js), on
// a parser for well-formed HTML: elements, attributes, text, comments, raw text in
// <script> and <style>, void elements, character references. No layout, no CSS, no
// script: a click only counts and flips `aria-expanded`. It parses a saved 2 MB results
// page in under a second, so a new real page can be tried as it is before it is reduced.
"use strict";

const fs = require("fs");
const path = require("path");

const VOID = new Set([
    "AREA", "BASE", "BR", "COL", "EMBED", "HR", "IMG", "INPUT", "LINK", "META", "SOURCE",
    "TRACK", "WBR",
]);
const RAW = new Set(["SCRIPT", "STYLE"]);

class Text {
    constructor(value, parent) {
        this.nodeType = 3;
        this.nodeValue = value;
        this.parentNode = parent;
        this.childNodes = [];
    }
}

class Element {
    constructor(name, attrs, parent) {
        this.nodeType = 1;
        this.tagName = name.toUpperCase();
        this.attrs = attrs;
        this.parentNode = parent;
        this.childNodes = [];
        this.clicks = 0;
    }
    getAttribute(name) {
        const v = this.attrs.get(name.toLowerCase());
        return v === undefined ? null : v;
    }
    setAttribute(name, value) {
        this.attrs.set(name.toLowerCase(), String(value));
    }
    click() {
        this.clicks += 1;
        clicked.push(this);
        if (this.getAttribute("aria-expanded") === "false") this.setAttribute("aria-expanded", "true");
    }
}

const clicked = [];

function decode(s) {
    const named = { amp: "&", lt: "<", gt: ">", quot: '"', apos: "'", nbsp: " ", mdash: "—", hellip: "…" };
    return s.replace(/&(#x[0-9a-f]+|#\d+|[a-z]+);/gi, (m, e) => {
        if (e[0] === "#") {
            const n = e[1] === "x" || e[1] === "X" ? parseInt(e.slice(2), 16) : parseInt(e.slice(1), 10);
            return Number.isFinite(n) ? String.fromCodePoint(n) : m;
        }
        return Object.prototype.hasOwnProperty.call(named, e.toLowerCase()) ? named[e.toLowerCase()] : m;
    });
}

function parse(html) {
    const doc = new Element("#document", new Map(), null);
    let cur = doc;
    let i = 0;
    const text = (s) => {
        if (s) cur.childNodes.push(new Text(decode(s), cur));
    };
    while (i < html.length) {
        const lt = html.indexOf("<", i);
        if (lt < 0) {
            text(html.slice(i));
            break;
        }
        text(html.slice(i, lt));
        if (html.startsWith("<!--", lt)) {
            const end = html.indexOf("-->", lt + 4);
            i = end < 0 ? html.length : end + 3;
            continue;
        }
        if (html[lt + 1] === "!" || html[lt + 1] === "?") {
            const end = html.indexOf(">", lt);
            i = end < 0 ? html.length : end + 1;
            continue;
        }
        if (html[lt + 1] === "/") {
            const end = html.indexOf(">", lt);
            const name = html.slice(lt + 2, end).trim().toUpperCase();
            // Close up to the matching open element; a stray end tag is dropped.
            for (let n = cur; n && n !== doc; n = n.parentNode) {
                if (n.tagName === name) {
                    cur = n.parentNode;
                    break;
                }
            }
            i = end + 1;
            continue;
        }
        const m = /^<([a-zA-Z][\w:-]*)/.exec(html.slice(lt));
        if (!m) {
            text("<");
            i = lt + 1;
            continue;
        }
        let j = lt + m[0].length;
        const attrs = new Map();
        const re = /\s*([^\s=/>]+)(?:\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+)))?/y;
        for (;;) {
            re.lastIndex = j;
            const a = re.exec(html);
            if (!a || a[0].trim() === "") break;
            attrs.set(a[1].toLowerCase(), decode(a[2] ?? a[3] ?? a[4] ?? ""));
            j = re.lastIndex;
        }
        const close = html.indexOf(">", j);
        const selfClosing = html[close - 1] === "/";
        const el = new Element(m[1], attrs, cur);
        cur.childNodes.push(el);
        i = close + 1;
        if (RAW.has(el.tagName)) {
            const end = html.toLowerCase().indexOf("</" + el.tagName.toLowerCase(), i);
            const stop = end < 0 ? html.length : end;
            if (stop > i) el.childNodes.push(new Text(html.slice(i, stop), el));
            i = end < 0 ? html.length : html.indexOf(">", end) + 1;
            continue;
        }
        if (!VOID.has(el.tagName) && !selfClosing) cur = el;
    }
    return doc;
}

function find(root, test) {
    const stack = [root];
    while (stack.length) {
        const n = stack.shift();
        if (n.nodeType === 1 && test(n)) return n;
        stack.unshift(...n.childNodes.filter((c) => c.nodeType === 1));
    }
    return null;
}

function documentOf(html) {
    const root = parse(html);
    const meta = (name) => {
        const m = find(root, (n) => n.tagName === "META" && n.getAttribute("name") === name);
        return m ? m.getAttribute("content") : null;
    };
    const titleEl = find(root, (n) => n.tagName === "TITLE");
    const document = {
        readyState: meta("ermine-test-ready") || "complete",
        body: find(root, (n) => n.tagName === "BODY"),
        title: titleEl ? titleEl.childNodes.map((c) => c.nodeValue || "").join("") : "",
        getElementById: (id) => find(root, (n) => n.getAttribute("id") === id),
    };
    const url = meta("ermine-test-url") || "https://www.google.com/search?q=test";
    return { document, location: { href: url } };
}

function main() {
    const args = process.argv.slice(2);
    const file = args.find((a) => !a.startsWith("--"));
    if (!file) {
        console.error("usage: run.js FIXTURE.html [--expand] [--ready=STATE]");
        process.exit(2);
    }
    const src = fs.readFileSync(path.join(__dirname, "../../../crates/ermine-app/src/js/serp.js"), "utf8");
    const { document, location } = documentOf(fs.readFileSync(file, "utf8"));
    const ready = args.find((a) => a.startsWith("--ready="));
    if (ready) document.readyState = ready.slice("--ready=".length);
    const extract = new Function("document", "location", "return (" + src + "\n);")(document, location);
    const out = extract({ expand: args.includes("--expand") });
    out.clicked = clicked.map((n) => n.getAttribute("id") || n.getAttribute("aria-label") || n.tagName);
    process.stdout.write(JSON.stringify(out) + "\n");
}

main();
