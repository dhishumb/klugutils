// A search results page Ermine loaded out of sight (`shell/serp.rs`, RPC
// `search.results`): its first 10 results, the AI Overview when the page has one, and
// what the page is when it is not a results page. This file is the whole extractor, so
// it can be fixed alone when Google changes its markup; `ermine_core::serp` checks and
// caps what it returns, and `tools/testpages/serp/` holds the synthetic fixtures it is
// tested against (`node tools/testpages/serp/run.js`, run by `cargo test -p ermine-core`).
//
// It reads structure, never Google's generated class names:
// - a result is an `<a href>` holding an `<h3>` (its title), inside `#rso` (else
//   `#search`, `[role=main]`, the body);
// - not one in an ad (`#tads`, `#tadsb`, `#bottomads`, `[data-text-ad]`, an `aria-label`
//   of "Ads" or "Sponsored"), a carousel (`<g-scrolling-carousel>`), or a block headed
//   "People also ask", "Videos", "Images", "Related searches" and the like;
// - its link with Google's `/url?q=` redirect taken off; Google's own pages skipped;
// - its snippet: the `[data-sncf]` text of its block (the largest element holding no
//   other result), else the longest text there that is not its title or its address;
// - the overview: the element labelled "AI Overview" (`aria-label`), else the text
//   "AI Overview" as a heading; its block climbs from there to the largest ancestor
//   holding no result; its text is that block's, line by line, without its links (which
//   are its sources) and without the buttons' words; "pending" while it says it is
//   generating, is `aria-busy`, or holds almost nothing yet.
// - not a results page: `consent.` hosts or a "Before you continue" page (consent),
//   `/sorry/`, a reCAPTCHA or "unusual traffic" (captcha), `accounts.google.com`
//   (signin), no results (unrecognised); about:blank or a document still parsing is
//   "loading".
//
// Only these DOM calls are used, so the fixtures run under a small DOM in Node:
// `document.getElementById`, `.body`, `.readyState`, `.title`, `location.href`, and on nodes
// `nodeType`, `nodeValue`, `childNodes`, `parentNode`, `tagName`, `getAttribute`,
// `setAttribute`, `click`. It leaves no global behind. `opts.expand`: click a collapsed
// overview's "Show more" once (marked `data-ermine-expanded` so it is not clicked twice).
// The shell calls it as `(this file)(opts)`.
(function (opts) {
    "use strict";
    opts = opts || {};
    const MAX = 10;
    const SNIPPET_MAX = 320;
    const SUMMARY_MAX = 4000;
    const SOURCES_MAX = 8;
    const here = String(location.href);
    let page;
    try {
        page = new URL(here);
    } catch (_) {
        return { v: 1, status: "loading", ready: "", url: here, results: [], summary: null };
    }
    const ready = String(document.readyState || "");
    if (!/^https?:$/.test(page.protocol) || ready === "loading" || !document.body) {
        return { v: 1, status: "loading", ready, url: here, results: [], summary: null };
    }

    const tag = (n) => (n && n.nodeType === 1 ? String(n.tagName).toUpperCase() : "");
    const attr = (n, a) => (n && n.nodeType === 1 ? n.getAttribute(a) : null);
    const kids = (n) => Array.prototype.filter.call(n.childNodes || [], (c) => c.nodeType === 1);
    const up = (n) => {
        const p = n && n.parentNode;
        return p && p.nodeType === 1 ? p : null;
    };
    const inside = (n, box) => {
        for (let p = n; p; p = up(p)) if (p === box) return true;
        return false;
    };
    // Every element under `root`, in document order.
    const all = (root) => {
        const out = [];
        const stack = [root];
        while (stack.length) {
            const n = stack.pop();
            out.push(n);
            const k = kids(n);
            for (let i = k.length - 1; i >= 0; i--) stack.push(k[i]);
        }
        return out;
    };
    const SILENT = { SCRIPT: 1, STYLE: 1, NOSCRIPT: 1, TEMPLATE: 1, SVG: 1, IFRAME: 1 };
    const BLOCK = {
        ADDRESS: 1, ARTICLE: 1, ASIDE: 1, BLOCKQUOTE: 1, BR: 1, DD: 1, DIV: 1, DL: 1, DT: 1,
        FIGCAPTION: 1, FIGURE: 1, FOOTER: 1, H1: 1, H2: 1, H3: 1, H4: 1, H5: 1, H6: 1,
        HEADER: 1, HR: 1, LI: 1, MAIN: 1, OL: 1, P: 1, PRE: 1, SECTION: 1, TABLE: 1, TR: 1,
        UL: 1,
    };
    const squash = (s) => String(s || "").replace(/\s+/g, " ").trim();
    // The text of `n`, on one line (no script or style).
    const text = (n) => {
        const parts = [];
        const walk = (m) => {
            for (const c of Array.prototype.slice.call(m.childNodes || [])) {
                if (c.nodeType === 3) parts.push(c.nodeValue || "");
                else if (c.nodeType === 1 && !SILENT[tag(c)]) {
                    walk(c);
                    if (BLOCK[tag(c)]) parts.push(" ");
                }
            }
        };
        walk(n);
        return squash(parts.join(""));
    };
    const cut = (s, max) => (s.length > max ? s.slice(0, max - 1).trimEnd() + "…" : s);

    const isGoogle = (host) => /(^|\.)google\.[a-z.]+$/i.test(host) || /(^|\.)googleadservices\.com$/i.test(host);
    // The page a link leads to: absolute, Google's `/url?q=` redirect taken off; null for
    // Google's own pages (another search, an image search, a sign-in) and anything not
    // http(s).
    const target = (a) => {
        const raw = attr(a, "href");
        if (!raw || /^\s*javascript:/i.test(raw)) return null;
        let u;
        try {
            u = new URL(raw, here);
        } catch (_) {
            return null;
        }
        if (isGoogle(u.hostname) && u.pathname === "/url") {
            const q = u.searchParams.get("q") || u.searchParams.get("url");
            if (!q) return null;
            try {
                u = new URL(q);
            } catch (_) {
                return null;
            }
        }
        if (!/^https?:$/.test(u.protocol) || isGoogle(u.hostname)) return null;
        return u;
    };
    const siteOf = (u) => u.hostname.replace(/^www\./i, "");

    const root =
        document.getElementById("rso") ||
        document.getElementById("search") ||
        all(document.body).find((n) => attr(n, "role") === "main") ||
        document.body;

    // ---- what the page is, when it is not a results page ---------------------------------
    const host = page.hostname;
    const bodyText = () => text(document.body);
    const notResults = () => {
        if (/^consent\./i.test(host)) return "consent";
        if (/^accounts\.google\./i.test(host)) return "signin";
        if (/^\/sorry\//.test(page.pathname) || document.getElementById("captcha-form")) return "captcha";
        const els = all(document.body);
        if (els.some((n) => /(^|\s)g-recaptcha(\s|$)/.test(attr(n, "class") || ""))) return "captcha";
        if (els.some((n) => /consent\.google\./i.test(attr(n, "action") || ""))) return "consent";
        const t = bodyText();
        if (/unusual traffic from your computer network/i.test(t)) return "captcha";
        if (/before you continue to google/i.test(t)) return "consent";
        if (/^sign in\b/i.test(squash(document.title || ""))) return "signin";
        return "unrecognised";
    };

    // ---- results -------------------------------------------------------------------------
    const hasH3 = (a) => all(a).some((n) => tag(n) === "H3");
    const anchors = all(root).filter((n) => tag(n) === "A" && attr(n, "href") && hasH3(n));

    const AD_IDS = { tads: 1, tadsb: 1, bottomads: 1 };
    const SKIP_HEADINGS =
        /^(people also ask|people also search for|related searches|videos|short videos|images|top stories|things to know|what people are saying|discussions and forums|perspectives|from sources across the web|sponsored|ads)\b/i;
    const isHeading = (n) => {
        const t = tag(n);
        return t === "H1" || t === "H2" || (attr(n, "role") === "heading" && t !== "H3");
    };
    // The first text node under `n`.
    const firstText = (n) => {
        for (const c of Array.prototype.slice.call(n.childNodes || [])) {
            if (c.nodeType === 3 && squash(c.nodeValue)) return c;
            if (c.nodeType === 1 && !SILENT[tag(c)]) {
                const f = firstText(c);
                if (f) return f;
            }
        }
        return null;
    };
    // The blocks a skipped heading starts ("People also ask", "Videos", ...): from the
    // heading up to the largest ancestor below the results' container that starts with it
    // and holds no other heading.
    const skipped = [];
    for (const h of all(root)) {
        if (!isHeading(h) || !SKIP_HEADINGS.test(text(h))) continue;
        let box = h;
        for (;;) {
            const p = up(box);
            if (!p || p === root || p === document.body) break;
            const f = firstText(p);
            if (!f || !inside(f, h)) break;
            if (all(p).some((o) => o !== h && !inside(o, h) && isHeading(o))) break;
            box = p;
        }
        skipped.push(box);
    }
    const excluded = (a) => {
        if (skipped.some((box) => inside(a, box))) return true;
        for (let p = a; p && p !== document.body; p = up(p)) {
            if (AD_IDS[attr(p, "id") || ""]) return true;
            if (attr(p, "data-text-ad") !== null) return true;
            if (/^(ads|sponsored)\b/i.test(attr(p, "aria-label") || "")) return true;
            if (tag(p) === "G-SCROLLING-CAROUSEL") return true;
            if (p === root) break;
        }
        return false;
    };

    // ---- the AI Overview -----------------------------------------------------------------
    const OVERVIEW = /^ai overview$/i;
    const overviewHead = () => {
        const els = all(document.body);
        const labelled = els.find((n) => OVERVIEW.test(squash(attr(n, "aria-label"))));
        if (labelled) return labelled;
        for (const n of els) {
            if (SILENT[tag(n)]) continue;
            for (const c of Array.prototype.slice.call(n.childNodes || [])) {
                if (c.nodeType === 3 && OVERVIEW.test(squash(c.nodeValue))) return n;
            }
        }
        return null;
    };
    const BOUNDARY = { rso: 1, search: 1, center_col: 1, rcnt: 1, main: 1 };
    const overviewBlock = (head) => {
        let box = head;
        for (;;) {
            const p = up(box);
            if (!p || p === document.body || BOUNDARY[attr(p, "id") || ""] || tag(p) === "MAIN") break;
            if (anchors.some((a) => inside(a, p) && !inside(a, box))) break;
            box = p;
        }
        return box;
    };
    // The overview's own words (its buttons and notes), dropped from a line made of nothing
    // else.
    const CHROME = [
        /ai overview/gi, /show (more|all|less)/gi, /learn more/gi, /listen/gi, /share/gi,
        /copy/gi, /(positive |negative )?feedback/gi, /thank you[^.]*\.?/gi,
        /dive deeper in ai mode/gi, /ai responses may include mistakes[^.]*\.?/gi,
        /generative ai is experimental[^.]*\.?/gi, /an ai overview is not available[^.]*\.?/gi,
        /\+\s*\d+/g, /\b\d+ sites?\b/gi, /\bmore\b/gi,
    ];
    const chromeOnly = (l) => !CHROME.reduce((s, re) => s.replace(re, " "), l).replace(/[\s.·|•]+/g, "");
    const PENDING = /^(generating|searching|thinking|loading)\b/i;
    // The block's text line by line: block elements break lines, list items get a bullet,
    // links (the sources) and buttons are left out.
    const overviewLines = (box) => {
        const lines = [];
        let line = "";
        const flush = () => {
            const s = squash(line);
            if (s) lines.push(s);
            line = "";
        };
        const walk = (m) => {
            for (const c of Array.prototype.slice.call(m.childNodes || [])) {
                if (c.nodeType === 3) {
                    line += c.nodeValue || "";
                    continue;
                }
                if (c.nodeType !== 1) continue;
                const t = tag(c);
                const role = attr(c, "role");
                if (SILENT[t] || t === "A" || t === "BUTTON" || role === "button") continue;
                if (attr(c, "aria-hidden") === "true") continue;
                if (BLOCK[t]) flush();
                if (t === "LI") line += "• ";
                walk(c);
                if (BLOCK[t]) flush();
            }
        };
        walk(box);
        flush();
        const out = [];
        for (const l of lines) {
            if (chromeOnly(l) || l === out[out.length - 1]) continue;
            out.push(l);
        }
        return out;
    };
    const expandOnce = (box) => {
        if (!opts.expand) return false;
        for (const n of all(box)) {
            const t = tag(n);
            if (t !== "BUTTON" && attr(n, "role") !== "button") continue;
            if (attr(n, "aria-expanded") === "true" || attr(n, "data-ermine-expanded") !== null) continue;
            if (!/^(show more|show all)$/i.test(text(n))) continue;
            n.setAttribute("data-ermine-expanded", "1");
            try {
                n.click();
            } catch (_) {
                return false;
            }
            return true;
        }
        return false;
    };
    const summary = (() => {
        const head = overviewHead();
        if (!head) return null;
        const box = overviewBlock(head);
        const expanded = expandOnce(box);
        const lines = overviewLines(box);
        const body = lines.join("\n");
        const busy = all(box).some((n) => attr(n, "aria-busy") === "true");
        const sources = [];
        const seen = {};
        for (const a of all(box)) {
            if (tag(a) !== "A") continue;
            const u = target(a);
            if (!u || seen[u.href]) continue;
            seen[u.href] = 1;
            // Its label, else its heading, else its first words (a card says the site after
            // the title).
            const h = all(a).find((n) => /^H[1-6]$/.test(tag(n)));
            const first = firstText(a);
            const title =
                squash(attr(a, "aria-label")) || (h && text(h)) || (first && squash(first.nodeValue)) || siteOf(u);
            sources.push({ title: cut(title, 160), url: u.href, site: siteOf(u) });
            if (sources.length >= SOURCES_MAX) break;
        }
        const pending = busy || body.length < 60 || PENDING.test(lines[0] || "");
        return {
            state: pending ? "pending" : "ready",
            text: cut(body, SUMMARY_MAX),
            sources,
            expanded,
            _box: box,
        };
    })();
    const overviewBox = summary ? summary._box : null;
    if (summary) delete summary._box;

    const results = [];
    const seen = {};
    for (const a of anchors) {
        if (results.length >= MAX) break;
        if (overviewBox && inside(a, overviewBox)) continue;
        if (excluded(a)) continue;
        const u = target(a);
        if (!u || seen[u.href]) continue;
        const h3 = all(a).find((n) => tag(n) === "H3");
        const title = text(h3);
        if (!title) continue;
        seen[u.href] = 1;
        // The result's block: the largest ancestor holding no other result.
        let block = a;
        for (;;) {
            const p = up(block);
            if (!p || p === root || p === document.body) break;
            if (anchors.some((o) => o !== a && inside(o, p) && !inside(o, a))) break;
            block = p;
        }
        let snippet = "";
        const own = all(block).filter((n) => !inside(n, a) && !inside(a, n));
        const marked = own.find((n) => attr(n, "data-sncf") !== null && text(n).length >= 20);
        if (marked) {
            snippet = text(marked);
        } else {
            const addr = new RegExp("^(https?://)?(www\\.)?" + siteOf(u).replace(/[.*+?^${}()|[\]\\]/g, "\\$&"), "i");
            for (const n of own) {
                const t = tag(n);
                if (t === "CITE" || SILENT[t] || (t !== "DIV" && t !== "SPAN" && t !== "P")) continue;
                const s = text(n);
                if (s.length < 25 || addr.test(s) || s === title) continue;
                // The deepest element holding the text: none of its children holds most of it.
                if (kids(n).some((k) => text(k).length >= s.length * 0.8)) continue;
                if (s.length > snippet.length) snippet = s;
            }
        }
        results.push({ title: cut(title, 200), url: u.href, site: siteOf(u), snippet: cut(snippet, SNIPPET_MAX) });
    }

    const status = results.length ? "ok" : notResults();
    return { v: 1, status, ready, url: here, results, summary };
})
