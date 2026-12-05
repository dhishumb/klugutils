// Link navigation (`crates/ermine-app/src/js/linknav.js`, on top of `hints.js`) under
// Node, in a small fake DOM: only what the two scripts touch (elements with boxes and
// computed styles, open and closed shadow roots, a selector subset, MutationObserver,
// requestAnimationFrame, elementFromPoint). Run by `cargo test -p ermine-core`
// (`crates/ermine-core/tests/linknav_js.rs`, one test per scenario):
//
//     node tools/testpages/linknav/run.js            # every scenario
//     node tools/testpages/linknav/run.js order      # one
//
// Prints `ok NAME` per scenario and exits 1 on the first failure. The fake DOM is not a
// browser: boxes are given, not laid out; what it pins down is the scripts' logic
// (order, what is skipped, where a step starts, the ends, the text-field rule, removal,
// what a follow answers).
"use strict";

const fs = require("fs");
const path = require("path");
const vm = require("vm");
const assert = require("assert");

const JS = path.join(__dirname, "../../../crates/ermine-app/src/js");
const HINTS = fs.readFileSync(path.join(JS, "hints.js"), "utf8");
const LINKNAV = fs.readFileSync(path.join(JS, "linknav.js"), "utf8");

// The `all` hint group's kind of selector (a subset the fake engine understands).
const ALL = [
    "a", "area", "textarea", "select", 'input:not([type="hidden"])', "button", "iframe",
    "img", "[onclick]", '[role="link"]', '[role="button"]',
    '[tabindex]:not([tabindex="-1"])', '[contenteditable]:not([contenteditable="false"])',
].join(", ");

// --- Selectors -----------------------------------------------------------------------

function splitTop(s) {
    const out = [];
    let depth = 0;
    let cur = "";
    for (const ch of s) {
        if (ch === "(") depth++;
        if (ch === ")") depth--;
        if (ch === "," && depth === 0) {
            out.push(cur.trim());
            cur = "";
        } else {
            cur += ch;
        }
    }
    if (cur.trim()) out.push(cur.trim());
    return out;
}

// One compound selector: tag? ([attr] | [attr=v] | :not(...) | :pseudo)*
function parseCompound(s) {
    const m = /^([a-zA-Z*][a-zA-Z0-9-]*)?/.exec(s);
    const parts = {tag: m[1] && m[1] !== "*" ? m[1].toLowerCase() : null, tests: []};
    let rest = s.slice(m[0].length);
    while (rest) {
        let r;
        if ((r = /^\[([a-zA-Z-]+)(?:=("([^"]*)"|[^\]]*))?\]/.exec(rest))) {
            const name = r[1];
            const value = r[2] === undefined ? null : (r[3] !== undefined ? r[3] : r[2]);
            parts.tests.push((el) => el.hasAttribute(name) &&
                (value === null || el.getAttribute(name) === value));
        } else if ((r = /^:not\(/.exec(rest))) {
            let depth = 1;
            let i = 5;
            for (; i < rest.length && depth; i++) {
                if (rest[i] === "(") depth++;
                if (rest[i] === ")") depth--;
            }
            const inner = parseCompound(rest.slice(5, i - 1));
            parts.tests.push((el) => !matchCompound(el, inner));
            r = [rest.slice(0, i)];
        } else if ((r = /^:([a-z-]+)/.exec(rest))) {
            const pseudo = r[1];
            parts.tests.push((el) => {
                if (pseudo === "disabled") {
                    return ["button", "input", "select", "textarea"].includes(el.localName) &&
                        el.hasAttribute("disabled");
                }
                return false; // :modal, :popover-open: never in these pages.
            });
        } else {
            throw new SyntaxError("fake DOM: unsupported selector " + s);
        }
        rest = rest.slice(r[0].length);
    }
    return parts;
}

function matchCompound(el, c) {
    if (el.nodeType !== 1) return false;
    if (c.tag && el.localName !== c.tag) return false;
    return c.tests.every((t) => t(el));
}

function matches(el, sel) {
    return splitTop(sel).some((s) => matchCompound(el, parseCompound(s)));
}

// Descendants in document order, not entering shadow roots.
function descendants(root) {
    const out = [];
    (function walk(n) {
        for (const c of n.childNodes) {
            if (c.nodeType === 1) {
                out.push(c);
                walk(c);
            }
        }
    })(root);
    return out;
}

function queryAll(root, sel) {
    const counts = root.ownerDocumentOrSelf().queries;
    counts.set(sel, (counts.get(sel) || 0) + 1);
    if (sel === "*") return descendants(root);
    const list = splitTop(sel).map(parseCompound);
    return descendants(root).filter((el) => list.some((c) => matchCompound(el, c)));
}

// --- Mutations -----------------------------------------------------------------------

function contains(target, node) {
    for (let n = node; n; n = n.parentNode) {
        if (n === target) return true;
    }
    return false;
}

class World {
    constructor() {
        this.observers = [];
        this.frames = [];
    }
    notify(target, record) {
        for (const mo of this.observers) {
            if (mo.targets.some((t) => contains(t, target))) {
                mo.queue.push(record);
            }
        }
    }
}

// --- Nodes ---------------------------------------------------------------------------

class Node0 {
    constructor(doc) {
        this._doc = doc;
        this.childNodes = [];
        this.parentNode = null;
    }
    ownerDocumentOrSelf() {
        return this._doc || this;
    }
    appendChild(c) {
        if (c.parentNode) c.remove();
        c.parentNode = this;
        this.childNodes.push(c);
        this.ownerDocumentOrSelf().world.notify(this, {
            type: "childList", target: this, addedNodes: [c], removedNodes: [],
        });
        return c;
    }
    querySelectorAll(sel) {
        return queryAll(this, sel);
    }
    querySelector(sel) {
        return queryAll(this, sel)[0] || null;
    }
    getRootNode() {
        let n = this;
        while (n.parentNode) n = n.parentNode;
        return n;
    }
    getElementById(id) {
        return descendants(this).find((e) => e.getAttribute("id") === id) || null;
    }
    elementFromPoint(x, y) {
        let hit = null;
        for (const el of descendants(this)) {
            if (!rendered(el) || el.noPointer()) continue;
            const r = rectOf(el);
            if (x >= r.left && x < r.right && y >= r.top && y < r.bottom) hit = el;
        }
        return hit;
    }
}

class Element extends Node0 {
    constructor(doc, tag, attrs) {
        super(doc);
        this.nodeType = 1;
        this.localName = tag.toLowerCase();
        this.tagName = tag.toUpperCase();
        this.nodeName = this.tagName;
        this.attrs = new Map(Object.entries(attrs || {}));
        this.style = {};
        this.css = {};
        this.box = null;
        this.shadowRoot = null;
        this.text = "";
        this.clicks = 0;
        this.value = "";
    }
    get ownerDocument() {
        return this._doc;
    }
    get parentElement() {
        return this.parentNode && this.parentNode.nodeType === 1 ? this.parentNode : null;
    }
    get isConnected() {
        const root = this.getRootNode();
        if (root.nodeType === 9) return true;
        return !!(root.host && root.host.isConnected);
    }
    get textContent() {
        return this.text + this.childNodes.map((c) => c.textContent || "").join("");
    }
    get isContentEditable() {
        const v = this.getAttribute("contenteditable");
        return v !== null && v !== "false";
    }
    get disabled() {
        return this.attrs.has("disabled");
    }
    get readOnly() {
        return this.attrs.has("readonly");
    }
    get href() {
        if (this.localName !== "a" || !this.attrs.has("href")) return undefined;
        return new URL(this.attrs.get("href"), this._doc.location.href).href;
    }
    getAttribute(n) {
        return this.attrs.has(n) ? this.attrs.get(n) : null;
    }
    hasAttribute(n) {
        return this.attrs.has(n);
    }
    setAttribute(n, v) {
        this.attrs.set(n, String(v));
        this._doc.world.notify(this, {type: "attributes", target: this, attributeName: n});
    }
    matches(sel) {
        return matches(this, sel);
    }
    remove() {
        const p = this.parentNode;
        if (!p) return;
        p.childNodes.splice(p.childNodes.indexOf(this), 1);
        this.parentNode = null;
        this._doc.world.notify(p, {
            type: "childList", target: p, addedNodes: [], removedNodes: [this],
        });
    }
    attachShadow(init) {
        const r = new ShadowRoot(this);
        if (init.mode === "open") this.shadowRoot = r;
        this.closedShadow = r;
        return r;
    }
    noPointer() {
        return String(this.style.cssText || "").includes("pointer-events:none");
    }
    getBoundingClientRect() {
        return rectOf(this);
    }
    getClientRects() {
        return rendered(this) ? [rectOf(this)] : [];
    }
    scrollIntoView(opts) {
        const win = this._doc.defaultView;
        win.scrolls.push({el: this, opts: opts});
        if (fixedIn(this)) return;
        const r = rectOf(this);
        if (r.top < 0) win.scrollY += r.top;
        else if (r.bottom > win.innerHeight) win.scrollY += r.bottom - win.innerHeight;
    }
    focus() {
        this._doc.activeElement = this;
    }
    click() {
        this.clicks++;
    }
}

class ShadowRoot extends Node0 {
    constructor(host) {
        super(host.ownerDocument);
        this.nodeType = 11;
        this.host = host;
        this.activeElement = null;
    }
    get ownerDocument() {
        return this._doc;
    }
}

class Document extends Node0 {
    constructor(world, win) {
        super(null);
        this.world = world;
        this.nodeType = 9;
        this.queries = new Map();
        this.defaultView = win;
        this.location = win.location;
        this.documentElement = new Element(this, "html");
        this.appendChild(this.documentElement);
        this.body = new Element(this, "body");
        this.body.box = {x: 0, y: 0, w: 1000, h: 5000};
        this.documentElement.box = {x: 0, y: 0, w: 1000, h: 5000};
        this.documentElement.appendChild(this.body);
        this.activeElement = this.body;
        this.adoptedStyleSheets = [];
    }
    get isConnected() {
        return true;
    }
    createElement(tag) {
        return new Element(this, tag);
    }
    createDocumentFragment() {
        return {querySelector: (s) => {
            splitTop(s).map(parseCompound);
            return null;
        }};
    }
}

// --- Layout ----------------------------------------------------------------------------

function composedUp(el) {
    if (el.parentNode && el.parentNode.nodeType === 1) return el.parentNode;
    const root = el.getRootNode();
    return root && root.host ? root.host : null;
}

function inherited(el, prop, dflt) {
    for (let n = el; n; n = composedUp(n)) {
        if (n.css[prop] !== undefined) return n.css[prop];
    }
    return dflt;
}

function rendered(el) {
    if (!el.box || !el.isConnected) return false;
    for (let n = el; n; n = composedUp(n)) {
        if (n.css.display === "none") return false;
    }
    return true;
}

function fixedIn(el) {
    for (let n = el; n; n = composedUp(n)) {
        if (n.css.position === "fixed") return true;
    }
    return false;
}

function rectOf(el) {
    if (!rendered(el)) {
        return {left: 0, top: 0, right: 0, bottom: 0, width: 0, height: 0, x: 0, y: 0};
    }
    const win = el.ownerDocument.defaultView;
    const fixed = fixedIn(el);
    const x = el.box.x - (fixed ? 0 : win.scrollX);
    const y = el.box.y - (fixed ? 0 : win.scrollY);
    return {
        left: x, top: y, right: x + el.box.w, bottom: y + el.box.h,
        width: el.box.w, height: el.box.h, x: x, y: y,
    };
}

// --- The window --------------------------------------------------------------------------

function makePage() {
    const world = new World();
    const win = {
        innerWidth: 1000,
        innerHeight: 600,
        scrollX: 0,
        scrollY: 0,
        frameElement: null,
        location: {href: "https://example.test/page"},
        scrolls: [],
        listeners: [],
        rafs: [],
        CSS: {escape: (s) => s},
        console: console,
    };
    win.window = win;
    win.self = win;
    win.getComputedStyle = function (el) {
        return {
            getPropertyValue(p) {
                switch (p) {
                case "visibility":
                    return inherited(el, "visibility", "visible");
                case "cursor":
                    return inherited(el, "cursor", "auto");
                case "display":
                    return el.css.display || "block";
                case "opacity":
                    return el.css.opacity || "1";
                case "position":
                    return el.css.position || "static";
                case "z-index":
                    return el.css.zIndex || "auto";
                default:
                    return "";
                }
            },
        };
    };
    win.addEventListener = (type, fn, opts) => win.listeners.push({type, fn, opts});
    win.removeEventListener = (type, fn) => {
        win.listeners = win.listeners.filter((l) => !(l.type === type && l.fn === fn));
    };
    win.requestAnimationFrame = (cb) => win.rafs.push(cb);
    win.MutationObserver = class {
        constructor(cb) {
            this.cb = cb;
            this.targets = [];
            this.queue = [];
            world.observers.push(this);
        }
        observe(t) {
            if (!this.targets.includes(t)) this.targets.push(t);
        }
        disconnect() {
            this.targets = [];
            this.queue = [];
        }
    };
    win.resized = [];
    win.ResizeObserver = class {
        constructor(cb) {
            this.cb = cb;
        }
        observe(t) {
            win.resized.push(t);
        }
        disconnect() {
            win.resized = [];
        }
    };
    const doc = new Document(world, win);
    win.document = doc;
    vm.createContext(win);
    assert.strictEqual(vm.runInContext("window === globalThis", win), true);
    vm.runInContext(HINTS, win, {filename: "hints.js"});
    vm.runInContext(LINKNAV, win, {filename: "linknav.js"});
    const page = {
        win: win,
        doc: doc,
        nav: win.__ermine_linknav,
        // `h(tag, attrs, box, css)`: an element with a box (document px) under `parent`.
        add(parent, tag, attrs, box, css) {
            const el = doc.createElement(tag);
            for (const [k, v] of Object.entries(attrs || {})) el.attrs.set(k, String(v));
            el.box = box ? {x: box[0], y: box[1], w: box[2], h: box[3]} : null;
            Object.assign(el.css, css || {});
            (parent || doc.body).appendChild(el);
            return el;
        },
        link(id, y, extra) {
            return page.add(extra && extra.parent, "a",
                Object.assign({id: id, href: "/" + id}, extra && extra.attrs),
                [10, y, 80, 20], extra && extra.css);
        },
        // Deliver mutations, then animation frames, until both are quiet.
        flush() {
            for (let round = 0; round < 10; round++) {
                let any = false;
                for (const mo of world.observers) {
                    if (mo.queue.length) {
                        const q = mo.queue;
                        mo.queue = [];
                        mo.cb(q);
                        any = true;
                    }
                }
                const rafs = win.rafs;
                win.rafs = [];
                for (const cb of rafs) {
                    cb();
                    any = true;
                }
                if (!any) return;
            }
        },
        dispatch(type) {
            for (const l of win.listeners.slice()) {
                if (l.type === type) l.fn({type: type});
            }
        },
        step(dir, count) {
            return page.nav.step(dir, count || 1, ALL, true);
        },
        at() {
            const el = page.nav.highlighted();
            return el ? el.getAttribute("id") : null;
        },
        // The highlight box (in the closed shadow root of Ermine's host), or null.
        box() {
            const host = doc.documentElement.childNodes.find((n) => n.closedShadow);
            return host ? host.closedShadow.childNodes[0] : null;
        },
        builds() {
            return doc.queries.get(ALL) || 0;
        },
    };
    return page;
}

// A value from the page's realm as plain JSON (deepStrictEqual compares prototypes, and
// the page's objects have the context's).
function plain(v) {
    return v === undefined ? undefined : JSON.parse(JSON.stringify(v));
}

// Ids of the highlights `n` steps in `dir` visit.
function walk(page, dir, n) {
    const seen = [];
    for (let i = 0; i < n; i++) {
        page.step(dir);
        seen.push(page.at());
    }
    return seen;
}

// --- Scenarios ---------------------------------------------------------------------------

const scenarios = {
    // Document order across selector matches, pointer-cursor elements and open shadow
    // roots; images, frames, named anchors and what sits inside a link are not stops.
    order() {
        const p = makePage();
        const a1 = p.link("a1", 10);
        p.add(a1, "img", {id: "a1img"}, [10, 10, 20, 20]);
        p.add(null, "a", {id: "named", name: "top"}, [10, 30, 80, 20]);
        p.add(null, "div", {id: "clicky"}, [10, 40, 80, 20], {cursor: "pointer"});
        p.add(null, "img", {id: "photo"}, [10, 60, 80, 80]);
        p.add(null, "button", {id: "b1"}, [10, 150, 80, 20]);
        const host = p.add(null, "x-card", {id: "host"}, [10, 200, 300, 50]);
        const root = host.attachShadow({mode: "open"});
        const s1 = p.doc.createElement("a");
        s1.attrs.set("id", "s1");
        s1.attrs.set("href", "/s1");
        s1.box = {x: 20, y: 210, w: 60, h: 20};
        root.appendChild(s1);
        p.add(null, "iframe", {id: "frame"}, [10, 260, 300, 100]);
        p.link("a2", 400);
        p.add(null, "span", {id: "rolelink", role: "link"}, [10, 430, 80, 20]);
        p.add(null, "input", {id: "i1", type: "text"}, [10, 460, 80, 20]);
        p.add(null, "input", {id: "hidden-input", type: "hidden"}, [10, 490, 80, 20]);
        assert.deepStrictEqual(walk(p, 1, 7), ["a1", "clicky", "b1", "s1", "a2", "rolelink", "i1"]);
        assert.deepStrictEqual(walk(p, -1, 6), ["rolelink", "a2", "s1", "b1", "clicky", "a1"]);
    },

    // Hidden, zero-size, disabled, screen-reader-only and parked elements are skipped.
    hidden() {
        const p = makePage();
        p.link("a1", 10);
        p.link("none", 40, {css: {display: "none"}});
        p.link("invisible", 70, {css: {visibility: "hidden"}});
        p.link("transparent", 100, {css: {opacity: "0"}});
        p.add(null, "a", {id: "empty", href: "/e"}, [10, 130, 0, 0]);
        p.add(null, "button", {id: "off", disabled: ""}, [10, 160, 80, 20]);
        p.add(null, "button", {id: "aria-off", "aria-disabled": "true"}, [10, 190, 80, 20]);
        const wrap = p.add(null, "div", {}, [0, 220, 500, 40], {display: "none"});
        p.add(wrap, "a", {id: "in-none", href: "/n"}, [10, 220, 80, 20]);
        p.add(null, "a", {id: "sr-only", href: "/s"}, [10, 270, 1, 1]);
        p.add(null, "a", {id: "parked", href: "/p"}, [-10000, 300, 80, 20]);
        p.add(null, "a", {id: "inert", href: "/i", inert: ""}, [10, 330, 80, 20]);
        p.link("a2", 360);
        assert.deepStrictEqual(walk(p, 1, 3), ["a1", "a2", "a2"]);
    },

    // The first step starts where the reader is: in or below the viewport going down, in
    // or above it going up; a fixed header is passed over once the page is scrolled.
    start() {
        const p = makePage();
        const header = p.add(null, "nav", {id: "nav"}, [0, 0, 1000, 40], {position: "fixed"});
        p.add(header, "a", {id: "home", href: "/"}, [10, 10, 60, 20]);
        for (let i = 0; i < 20; i++) p.link("l" + i, 100 + i * 100);
        // At the top: the header's link is the first.
        assert.deepStrictEqual(walk(p, 1, 2), ["home", "l0"]);
        p.nav.clear();
        p.win.scrollY = 1000; // viewport shows y 1000..1600: l9 (y 1000) .. l14 (y 1500)
        p.step(1);
        assert.strictEqual(p.at(), "l9");
        p.nav.clear();
        p.step(-1);
        assert.strictEqual(p.at(), "l14");
        p.nav.clear();
        // A link cut by the top edge counts as in the viewport.
        p.win.scrollY = 1010;
        p.step(1);
        assert.strictEqual(p.at(), "l9");
        // Scrolled away from the highlight: the next step starts again where the reader is.
        p.win.scrollY = 300; // shows y 300..900: l2 .. l7
        p.step(1);
        assert.strictEqual(p.at(), "l2");
        p.win.scrollY = 1800; // l17 .. l19 below the fold (y 1800..2400)
        p.step(-1);
        assert.strictEqual(p.at(), "l19");
        // A page with only the pinned header on screen still gets it.
        p.nav.clear();
        p.win.scrollY = 4000;
        p.step(1);
        assert.strictEqual(p.at(), "home");
    },

    // Lynx stops at the ends: no wrap, no error, the highlight stays.
    ends() {
        const p = makePage();
        p.link("a1", 10);
        p.link("a2", 40);
        p.step(-1);
        assert.strictEqual(p.at(), "a2");
        let r = p.step(1);
        assert.strictEqual(p.at(), "a2");
        assert.strictEqual(r.end, true);
        assert.strictEqual(r.moved, 0);
        p.step(-1);
        r = p.step(-1);
        assert.strictEqual(p.at(), "a1");
        assert.strictEqual(r.end, true);
        // A count stops at the end too.
        r = p.step(1, 5);
        assert.strictEqual(p.at(), "a2");
        assert.strictEqual(r.moved, 1);
        assert.strictEqual(r.end, true);
        // No candidates at all: nothing, quietly.
        const q = makePage();
        r = q.step(1);
        assert.strictEqual(q.at(), null);
        assert.deepStrictEqual([r.n, r.end], [0, true]);
    },

    // A text field with the focus keeps Shift+arrows (selection): nothing moves.
    field() {
        const p = makePage();
        p.link("a1", 10);
        const input = p.add(null, "input", {id: "q", type: "search"}, [10, 40, 200, 20]);
        const area = p.add(null, "textarea", {id: "t"}, [10, 70, 200, 60]);
        const rich = p.add(null, "div", {id: "rich", contenteditable: "true"}, [10, 140, 200, 60]);
        const button = p.add(null, "button", {id: "b"}, [10, 210, 80, 20]);
        for (const el of [input, area, rich]) {
            el.focus();
            assert.deepStrictEqual(plain(p.step(1)), {field: true}, el.getAttribute("id"));
            assert.strictEqual(p.at(), null);
        }
        // In an open shadow root too.
        const host = p.add(null, "x-editor", {}, [10, 300, 200, 60]);
        const root = host.attachShadow({mode: "open"});
        const inner = p.doc.createElement("textarea");
        inner.box = {x: 10, y: 300, w: 200, h: 60};
        root.appendChild(inner);
        p.doc.activeElement = host;
        root.activeElement = inner;
        assert.deepStrictEqual(plain(p.step(1)), {field: true});
        // A read-only field and a button are not text fields.
        input.attrs.set("readonly", "");
        input.focus();
        p.step(1);
        assert.strictEqual(p.at(), "a1");
        button.focus();
        p.step(1);
        assert.strictEqual(p.at(), "q");
    },

    // The highlight goes with its element, with the URL, and on clear (Escape).
    removed() {
        const p = makePage();
        p.link("a1", 10);
        const a2 = p.link("a2", 40);
        p.link("a3", 70);
        walk(p, 1, 2);
        assert.strictEqual(p.at(), "a2");
        assert.ok(p.box(), "a box is drawn");
        a2.remove();
        p.flush();
        assert.strictEqual(p.at(), null, "removed element: no highlight");
        assert.strictEqual(p.box(), null, "and no box");
        // The list is rebuilt: a2 is no stop any more.
        assert.deepStrictEqual(walk(p, 1, 2), ["a1", "a3"]);
        // A same-document navigation (pushState) drops it at the next step.
        p.win.location.href = "https://example.test/other";
        p.step(1);
        assert.strictEqual(p.at(), "a1");
        // Escape.
        assert.strictEqual(p.nav.clear(), true);
        assert.strictEqual(p.at(), null);
        assert.strictEqual(p.box(), null);
        assert.strictEqual(p.nav.clear(), false);
        // Hidden by the page: gone at the next frame.
        const a3 = p.doc.getElementById("a3");
        walk(p, 1, 2);
        assert.strictEqual(p.at(), "a3");
        a3.css.display = "none";
        p.dispatch("scroll");
        p.flush();
        assert.strictEqual(p.at(), null);
        // The page being hidden (navigation, back-forward cache).
        p.step(1);
        assert.strictEqual(p.at(), "a1");
        p.dispatch("pagehide");
        assert.strictEqual(p.at(), null);
    },

    // What a follow answers per kind of element; the shell clicks, focuses or opens.
    follow() {
        const p = makePage();
        p.link("a1", 10, {attrs: {target: "_blank"}});
        p.add(null, "button", {id: "b"}, [10, 40, 80, 20]);
        p.add(null, "input", {id: "q", type: "text"}, [10, 70, 200, 20]);
        p.add(null, "input", {id: "c", type: "checkbox"}, [10, 100, 20, 20]);
        p.link("covered", 130);
        p.add(null, "div", {id: "cover"}, [0, 125, 500, 40]);
        assert.strictEqual(p.nav.follow(), null, "no highlight: nothing");
        p.step(1);
        let d = p.nav.follow();
        assert.deepStrictEqual(
            [d.tag, d.link, d.editable, d.url, d.attrs.target],
            ["a", true, false, "https://example.test/a1", "_blank"]);
        assert.deepStrictEqual(plain(d.point), {x: 50, y: 20, hit: true});
        p.step(1);
        d = p.nav.follow();
        assert.deepStrictEqual([d.tag, d.link, d.editable, d.point.hit], ["button", false, false, true]);
        assert.strictEqual(p.nav.click(), true);
        assert.strictEqual(p.doc.getElementById("b").clicks, 1);
        p.step(1);
        d = p.nav.follow();
        assert.deepStrictEqual([d.tag, d.editable, d.point], ["input", true, undefined]);
        assert.strictEqual(p.nav.focus(), true);
        assert.strictEqual(p.doc.activeElement.getAttribute("id"), "q");
        p.doc.body.focus();
        p.step(1);
        d = p.nav.follow();
        assert.deepStrictEqual([d.tag, d.editable, d.point.hit], ["input", false, true]);
        p.step(1);
        assert.strictEqual(p.at(), "covered");
        d = p.nav.follow();
        assert.strictEqual(d.point.hit, false, "something covers it: the shell falls back");
    },

    // The box sits around its element, follows it on scroll, and is Ermine's own: no
    // page element gains an attribute, and the box is never a stop.
    overlay() {
        const p = makePage();
        const els = [p.link("a1", 100), p.link("a2", 900)];
        const before = els.map((e) => JSON.stringify([...e.attrs]));
        p.step(1);
        const box = p.box();
        assert.deepStrictEqual(
            [box.style.left, box.style.top, box.style.width, box.style.height],
            ["7px", "97px", "86px", "26px"]);
        p.win.scrollY = 50;
        p.dispatch("scroll");
        p.flush();
        assert.strictEqual(p.box().style.top, "47px");
        // a2 is below the fold: the step scrolls it into view (nearest edge).
        p.step(1);
        assert.strictEqual(p.at(), "a2");
        assert.strictEqual(p.win.scrolls.length, 1);
        assert.strictEqual(p.win.scrollY, 320);
        assert.deepStrictEqual(els.map((e) => JSON.stringify([...e.attrs])), before);
        assert.deepStrictEqual(walk(p, 1, 1), ["a2"], "the box is not a stop");
        const host = p.doc.documentElement.childNodes.find((n) => n.closedShadow);
        assert.strictEqual(host.shadowRoot, null, "closed shadow root");
        assert.ok(host.style.cssText.includes("pointer-events:none"));
        assert.strictEqual(host.getAttribute("aria-hidden"), "true");
        // Layout changes that are not scrolls: the document's and the element's size.
        assert.deepStrictEqual(p.win.resized.map((t) => t.getAttribute("id")), [null, "a2"]);
        p.nav.clear();
        assert.deepStrictEqual(p.win.resized, []);
        assert.ok(!p.win.listeners.some((l) => l.type === "scroll"), "no listener left");
    },

    // The list is built once; Ermine's own box does not make it stale, a page change does.
    cache() {
        const p = makePage();
        p.link("a1", 10);
        p.link("a2", 40);
        walk(p, 1, 2);
        p.flush();
        p.step(-1);
        assert.strictEqual(p.builds(), 1, "one scan for three steps");
        p.link("a3", 70);
        p.flush();
        p.nav.clear();
        assert.deepStrictEqual(walk(p, 1, 3), ["a1", "a2", "a3"]);
        assert.strictEqual(p.builds(), 2, "rescanned after the page changed");
        // Without a highlight the watch stops after the first change (nothing to follow).
        p.nav.clear();
        p.link("a4", 100);
        p.flush();
        p.link("a5", 130);
        p.flush();
        p.step(1);
        assert.strictEqual(p.builds(), 3);
    },

    // hints.js's own `find` after `collect` was split out of it: on screen only, the
    // selector's matches then the pointer-cursor ones, ids in that order.
    hints() {
        const p = makePage();
        p.link("a1", 10);
        p.add(null, "div", {id: "clicky"}, [10, 40, 80, 20], {cursor: "pointer"});
        p.link("below", 900);
        p.link("none", 70, {css: {display: "none"}});
        const a2 = p.link("a2", 100);
        a2.text = "two";
        const H = p.win.__ermine_hints;
        assert.strictEqual(H.find(ALL, true, true, 0, 1), 3);
        assert.deepStrictEqual(plain(H.find(ALL, true, true, 1, 2)), ["", "two", ""]);
        assert.strictEqual(H.element(2).getAttribute("id"), "clicky");
        assert.strictEqual(H.find(ALL, false, false, 0, 3), 4, "not only visible: all four links");
        assert.deepStrictEqual(plain(H.find("a[", true, false, 0, 4)).error.startsWith("Invalid"), true);
    },

    // The pure parts.
    pure() {
        const p = makePage();
        const {chainCompare, stepIndex} = p.nav.pure;
        const cmp = (a, b) => a - b;
        assert.ok(chainCompare([1], [2], cmp) < 0);
        assert.ok(chainCompare([2, 1], [3], cmp) < 0, "shadow content of an earlier host");
        assert.ok(chainCompare([2], [2, 0], cmp) < 0, "the host before its content");
        assert.ok(chainCompare([2, 5], [2, 3], cmp) > 0);
        const yes = () => true;
        const no = () => false;
        assert.strictEqual(stepIndex(3, 0, 1, yes, yes, no), 1);
        assert.strictEqual(stepIndex(3, 2, 1, yes, yes, no), -1);
        assert.strictEqual(stepIndex(3, 0, -1, yes, yes, no), -1);
        assert.strictEqual(stepIndex(4, 0, 1, (i) => i !== 1, yes, no), 2);
        assert.strictEqual(stepIndex(4, -1, 1, yes, (i) => i >= 2, no), 2);
        assert.strictEqual(stepIndex(4, -1, -1, yes, (i) => i <= 1, no), 1);
        assert.strictEqual(stepIndex(4, -1, 1, yes, yes, (i) => i < 2), 2);
        assert.strictEqual(stepIndex(4, -1, 1, yes, yes, yes), 0, "only pinned: the first");
        assert.strictEqual(stepIndex(0, -1, 1, yes, yes, no), -1);
    },

    // A page this script does not understand gets nothing, never an exception.
    quiet() {
        const p = makePage();
        p.link("a1", 10);
        p.doc.querySelectorAll = () => {
            throw new Error("broken page");
        };
        assert.strictEqual(p.step(1), null);
        assert.strictEqual(p.nav.follow(), null);
        assert.strictEqual(p.nav.focus(), false);
        assert.strictEqual(p.nav.click(), false);
        assert.strictEqual(p.nav.clear(), false);
        // Without hints.js, nothing either.
        delete p.win.__ermine_hints;
        assert.strictEqual(p.nav.step(1, 1, ALL, true), null);
    },
};

const only = process.argv[2];
const names = only ? [only] : Object.keys(scenarios);
for (const name of names) {
    const run = scenarios[name];
    if (!run) {
        console.error("no scenario " + name + "; have " + Object.keys(scenarios).join(" "));
        process.exit(2);
    }
    try {
        run();
    } catch (e) {
        console.error("FAIL " + name + ": " + (e && e.stack ? e.stack : e));
        process.exit(1);
    }
    console.log("ok " + name);
}
