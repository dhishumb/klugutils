// A search results page Ermine loaded out of sight (`shell/serp.rs`, RPC
// `search.results`): its first 10 results, the AI Overview when the page has one, and
// what the page is when it is not a results page. This file is the whole extractor, so
// it can be fixed alone when Google changes its markup; `ermine_core::serp` checks and
// caps what it returns. `tools/testpages/serp/` holds the fixtures it is tested against
// (`node tools/testpages/serp/run.js`, run by `cargo test -p ermine-core`), among them a
// sanitised copy of a real Google page (`google-2026-12.html`).
//
// It reads structure, ARIA and a few data attributes, never Google's generated class
// names, which change. What a real page (December 2026) showed and what is read:
// - a result is an `<a href>` holding an `<h3>` (its title), inside `#rso` (else
//   `#search`, `[role=main]`, the body);
// - its link: a plain address; Google's `/url?q=` redirect taken off; Google's
//   `/goto?url=<token>` redirect, whose token is opaque (the real address is nowhere in
//   the page), kept as it is: it is the link the page itself follows. Google's own pages
//   (another search, maps, sign-in) and ad clicks (`/aclk`) are skipped;
// - its site: the address's host; for a redirect, the host its `<cite>` shows
//   (`https://www.rust-lang.org › en-US`), else the site name the link shows besides its
//   title and cite (`Reddit · r/rust`);
// - its snippet: the `[data-sncf]` text of its block (the largest element holding no
//   other result), links left out ("Read more"), else the longest text there that is not
//   its title or its address;
// - not one in an ad (`#tads`, `#tadsb`, `#bottomads`, `[data-text-ad]`, an `aria-label`
//   of "Ads" or "Sponsored"), a carousel (`<g-scrolling-carousel>`), or a block headed
//   "People also ask", "Videos", "Discussions and forums" and the like; one result per
//   address and per title and site;
// - while the document is still parsing, results count once the parser is past their
//   container (an element follows it), so a half-streamed list is never answered;
// - the overview: the heading (`<h1>`-`<h6>`, `role=heading`) "AI Overview", else those
//   words on their own (not in an `aria-hidden` echo); its block climbs from there to the
//   largest ancestor holding no result (and not `[role=main]`). Its text is read from the
//   heading on, line by line: block elements break lines, list items get a bullet,
//   inline links keep their words, and these are left out: what Google's own "Copy"
//   leaves out (`[data-ignore-copy]`: the "AI Mode reply for" heading, the sources
//   panel), buttons, dialogs, status and feedback regions, form fields, source chips (a
//   link with no words or holding blocks), and `aria-hidden` elements, except those
//   hidden by the collapsed overview (`aria-hidden` with Google's `ahbak` mark), whose
//   text is the rest of the overview; the disclaimer ("AI can make mistakes") and what
//   follows it end the text. Its sources are the links outside that text (the
//   sources panel's cards, title from their `aria-label`), else the links inside it (the
//   chips); "pending" while it says it is generating, is `aria-busy`, or holds almost
//   nothing yet.
// - not a results page: `consent.` hosts or a "Before you continue" page (consent),
//   `/sorry/`, a reCAPTCHA or "unusual traffic" (captcha), `accounts.google.com`, a
//   sign-in form posting there, or a "Sign in" title that is not a results page's
//   (signin; a results page's own "Sign in" link is not one), no results (unrecognised);
//   about:blank, or a document still parsing with no result counted yet, is "loading".
//
// Only these DOM calls are used, so the fixtures run under a small DOM in Node:
// `document.getElementById`, `.body`, `.readyState`, `.title`, `location.href`, and on nodes
// `nodeType`, `nodeValue`, `childNodes`, `parentNode`, `tagName`, `getAttribute`,
// `setAttribute`, `click`. It leaves no global behind. `opts.expand`: click a collapsed
// overview's "Show more" once (the button whose `aria-controls` holds the overview, else
// one that says so; marked `data-ermine-expanded` so it is not clicked twice). The real
// page holds the collapsed text already, so the click only matters where it does not.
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
    if (!/^https?:$/.test(page.protocol) || !document.body) {
        return { v: 1, status: "loading", ready, url: here, results: [], summary: null };
    }
    const parsing = ready === "loading";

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
    // The text of `n`, on one line (no script or style, nor what `skip` refuses).
    const text = (n, skip) => {
        const parts = [];
        const walk = (m) => {
            for (const c of Array.prototype.slice.call(m.childNodes || [])) {
                if (c.nodeType === 3) parts.push(c.nodeValue || "");
                else if (c.nodeType === 1 && !SILENT[tag(c)] && !(skip && skip(c))) {
                    walk(c);
                    if (BLOCK[tag(c)]) parts.push(" ");
                }
            }
        };
        walk(n);
        return squash(parts.join(""));
    };
    const cut = (s, max) => (s.length > max ? s.slice(0, max - 1).trimEnd() + "…" : s);
    const isHeadingTag = (n) => /^H[1-6]$/.test(tag(n));

    const isGoogle = (host) => /(^|\.)google\.[a-z.]+$/i.test(host) || /(^|\.)googleadservices\.com$/i.test(host);
    const siteOf = (u) => u.hostname.replace(/^www\./i, "");
    // Where a link leads: `{url, real}`, `real` false for Google's opaque `/goto` redirect
    // (kept as the page has it); null for Google's own pages, ad clicks and anything not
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
        if (!/^https?:$/.test(u.protocol)) return null;
        if (!isGoogle(u.hostname)) return { url: u.href, real: true, host: siteOf(u) };
        if (u.pathname !== "/url" && u.pathname !== "/goto") return null;
        let opaque = false;
        for (const k of ["q", "url"]) {
            const v = u.searchParams.get(k);
            if (!v) continue;
            if (!/^https?:\/\//i.test(v)) {
                opaque = true;
                continue;
            }
            let r;
            try {
                r = new URL(v);
            } catch (_) {
                return null;
            }
            return isGoogle(r.hostname) ? null : { url: r.href, real: true, host: siteOf(r) };
        }
        return opaque && u.pathname === "/goto" ? { url: u.href, real: false, host: "" } : null;
    };
    // The host a breadcrumb shows (`https://www.rust-lang.org › en-US`, `docs.rs › x`).
    const hostIn = (s) => {
        const m = /^(?:https?:\/\/)?((?:[a-z0-9-]+\.)+[a-z][a-z0-9-]*)(?=$|[\s/›:])/i.exec(squash(s));
        return m ? m[1].toLowerCase().replace(/^www\./, "") : "";
    };
    // A site name: separators at its ends gone, ` · ` between its parts (spans with no space
    // between them, spaced by CSS, read "Reddit·r/rust").
    const trimSeps = (s) =>
        squash(s)
            .replace(/^[\s·›|•-]+|[\s·›|•-]+$/g, "")
            .replace(/\s*·\s*/g, " · ");

    const root =
        document.getElementById("rso") ||
        document.getElementById("search") ||
        all(document.body).find((n) => attr(n, "role") === "main") ||
        document.body;

    // ---- what the page is, when it is not a results page ---------------------------------
    const host = page.hostname;
    const notResults = () => {
        if (/^consent\./i.test(host)) return "consent";
        if (/^accounts\.google\./i.test(host)) return "signin";
        if (/^\/sorry\//.test(page.pathname) || document.getElementById("captcha-form")) return "captcha";
        const els = all(document.body);
        if (els.some((n) => /(^|\s)g-recaptcha(\s|$)/.test(attr(n, "class") || ""))) return "captcha";
        if (els.some((n) => tag(n) === "FORM" && /consent\.google\./i.test(attr(n, "action") || ""))) return "consent";
        if (els.some((n) => tag(n) === "FORM" && /^https?:\/\/accounts\.google\./i.test(attr(n, "action") || "")))
            return "signin";
        const t = text(document.body);
        if (/unusual traffic from your computer network/i.test(t)) return "captcha";
        if (/before you continue to google/i.test(t)) return "consent";
        // "Sign in - Google Accounts", never "sign in to x - Google Search".
        const title = squash(document.title || "");
        if (/^sign in\b/i.test(title) && !/google search$/i.test(title)) return "signin";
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
    // Whether the parser is past `n` (an element follows it in document order).
    const closed = (n) => {
        for (let p = n; p && p !== document.body; p = up(p)) {
            const q = up(p);
            if (!q) return false;
            const k = kids(q);
            if (k.indexOf(p) < k.length - 1) return true;
        }
        return false;
    };

    // ---- the AI Overview -----------------------------------------------------------------
    const OVERVIEW = /^ai overview$/i;
    // `aria-hidden`, except the collapsed overview's (Google marks those `ahbak`).
    const hidden = (n) => attr(n, "aria-hidden") === "true" && attr(n, "ahbak") === null;
    const overviewHead = () => {
        const els = all(document.body);
        const heading = els.find((n) => (isHeadingTag(n) || attr(n, "role") === "heading") && OVERVIEW.test(text(n)));
        if (heading) return heading;
        for (const n of els) {
            if (SILENT[tag(n)]) continue;
            for (const c of Array.prototype.slice.call(n.childNodes || [])) {
                if (c.nodeType !== 3 || !OVERVIEW.test(squash(c.nodeValue))) continue;
                let shown = true;
                for (let p = n; p; p = up(p)) if (hidden(p)) shown = false;
                if (shown) return n;
            }
        }
        return null;
    };
    const BOUNDARY = { rso: 1, search: 1, center_col: 1, rcnt: 1, main: 1 };
    const overviewBlock = (head) => {
        let box = head;
        for (;;) {
            const p = up(box);
            if (!p || p === document.body || BOUNDARY[attr(p, "id") || ""]) break;
            if (tag(p) === "MAIN" || attr(p, "role") === "main") break;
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
        /ai can make mistakes[^.]*\.?/gi,
        /generative ai is experimental[^.]*\.?/gi, /an ai overview is not available[^.]*\.?/gi,
        /\+\s*\d+/g, /\b\d+ sites?\b/gi, /\bmore\b/gi,
    ];
    const chromeOnly = (l) => !CHROME.reduce((s, re) => s.replace(re, " "), l).replace(/[\s.·|•]+/g, "");
    // Screen-reader marks around the highlighted first sentence.
    const MARKS = /\[highlight (start|end)\]/gi;
    const PENDING = /^(generating|searching|thinking|loading)\b/i;
    // The disclaimer under the answer: it and what follows (feedback, sharing) are not the
    // overview.
    const END = /^(ai can make mistakes|ai responses may include mistakes|generative ai is experimental)/i;
    const QUIET_ROLES = {
        button: 1, dialog: 1, alertdialog: 1, status: 1, alert: 1, region: 1, progressbar: 1,
        menu: 1, menuitem: 1, tooltip: 1, navigation: 1, search: 1, img: 1,
    };
    const FIELDS = { BUTTON: 1, TEXTAREA: 1, INPUT: 1, SELECT: 1, FORM: 1, LABEL: 1 };
    // Not part of the overview's text (`n` below its block).
    const quiet = (n) =>
        SILENT[tag(n)] || FIELDS[tag(n)] || QUIET_ROLES[attr(n, "role") || ""] ||
        attr(n, "data-ignore-copy") !== null || hidden(n);
    // A link that is a card or a chip, not words in a sentence.
    const isCard = (a) => !text(a) || all(a).some((n) => n !== a && (BLOCK[tag(n)] || isHeadingTag(n)));
    // The block's text line by line from `head` on, and the links met in it.
    const overviewRead = (box, head) => {
        const lines = [];
        const met = [];
        let line = "";
        let on = head === box;
        const flush = () => {
            const s = squash(line.replace(MARKS, " "));
            if (s) lines.push(s);
            line = "";
        };
        const walk = (m) => {
            for (const c of Array.prototype.slice.call(m.childNodes || [])) {
                if (c.nodeType === 3) {
                    if (on) line += c.nodeValue || "";
                    continue;
                }
                if (c.nodeType !== 1) continue;
                if (c === head) on = true;
                if (quiet(c)) continue;
                const t = tag(c);
                if (t === "A") {
                    if (on) met.push(c);
                    if (isCard(c)) continue;
                }
                const brk = BLOCK[t] || attr(c, "role") === "heading" || attr(c, "role") === "listitem";
                if (brk && on) flush();
                if (on && (t === "LI" || attr(c, "role") === "listitem")) line += "• ";
                walk(c);
                if (brk && on) flush();
            }
        };
        walk(box);
        flush();
        const out = [];
        for (const l of lines) {
            if (END.test(l)) break;
            if (chromeOnly(l) || l === out[out.length - 1]) continue;
            out.push(l);
        }
        return { lines: out, met };
    };
    // A source's site when its link is a redirect: the words before its title in its card
    // ("Reddit · r/rust"), else its label when the link has no words (a chip names the site).
    const siteNear = (a, title) => {
        let card = up(a);
        for (let i = 0; card && i < 3 && !text(card); i++) card = up(card);
        if (card) {
            const t = text(card, (n) => n === a);
            const key = title.slice(0, 20);
            // After the start: a card may name its site with the title's first word.
            const at = key ? t.indexOf(key, 1) : -1;
            if (at > 0 && at <= 60) return trimSeps(t.slice(0, at));
        }
        return text(a) ? "" : squash(attr(a, "aria-label"));
    };
    const expandOnce = (box, head) => {
        if (!opts.expand) return false;
        const buttons = all(box).filter(
            (n) =>
                (tag(n) === "BUTTON" || attr(n, "role") === "button") &&
                attr(n, "aria-expanded") !== "true" &&
                attr(n, "data-ermine-expanded") === null,
        );
        // The one that controls the overview, else the one that says "Show more".
        const controls = (n) => {
            const id = attr(n, "aria-controls");
            const el = id && document.getElementById(id);
            return !!el && (inside(head, el) || inside(el, box));
        };
        const says = (n) => /^show more\b/i.test(text(n)) || /^show more\b/i.test(squash(attr(n, "aria-label")));
        const n = buttons.find((b) => controls(b) && says(b)) || buttons.find(says);
        if (!n) return false;
        n.setAttribute("data-ermine-expanded", "1");
        try {
            n.click();
        } catch (_) {
            return false;
        }
        return true;
    };
    const summary = (() => {
        const head = overviewHead();
        if (!head) return null;
        const box = overviewBlock(head);
        const expanded = expandOnce(box, head);
        const read = overviewRead(box, head);
        const body = read.lines.join("\n");
        const busy = all(box).some((n) => attr(n, "aria-busy") === "true");
        // The sources panel (links outside the text), else the links in the text.
        const inBox = all(box);
        const dialogs = inBox.filter((n) => attr(n, "role") === "dialog");
        const outside = inBox.filter(
            (n) => tag(n) === "A" && read.met.indexOf(n) < 0 && !dialogs.some((d) => inside(n, d)),
        );
        const sourcesOf = (links) => {
            const out = [];
            const seen = {};
            for (const a of links) {
                const u = target(a);
                if (!u || seen[u.url]) continue;
                // Its label, else its heading, else its first words.
                const h = all(a).find((n) => isHeadingTag(n));
                const first = firstText(a);
                const title = squash(attr(a, "aria-label")) || (h && text(h)) || (first && squash(first.nodeValue)) || u.host;
                if (!title || seen["t:" + title.toLowerCase()]) continue;
                seen[u.url] = 1;
                seen["t:" + title.toLowerCase()] = 1;
                const site = u.real ? u.host : siteNear(a, title);
                out.push({ title: cut(title, 160), url: u.url, site });
                if (out.length >= SOURCES_MAX) break;
            }
            return out;
        };
        let sources = sourcesOf(outside);
        if (!sources.length) sources = sourcesOf(read.met);
        const pending = busy || body.length < 60 || PENDING.test(read.lines[0] || "");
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
    const counted = !parsing || closed(root);
    for (const a of counted ? anchors : []) {
        if (results.length >= MAX) break;
        if (overviewBox && inside(a, overviewBox)) continue;
        if (excluded(a)) continue;
        const u = target(a);
        if (!u || seen[u.url]) continue;
        const h3 = all(a).find((n) => tag(n) === "H3");
        const title = text(h3);
        if (!title) continue;
        // The result's block: the largest ancestor holding no other result.
        let block = a;
        for (;;) {
            const p = up(block);
            if (!p || p === root || p === document.body) break;
            if (anchors.some((o) => o !== a && inside(o, p) && !inside(o, a))) break;
            block = p;
        }
        const cite = all(block).find((n) => tag(n) === "CITE");
        const named = trimSeps(text(a, (n) => tag(n) === "H3" || tag(n) === "CITE"));
        const site = u.real ? u.host : hostIn(cite ? text(cite) : "") || named;
        const key = "t:" + title.toLowerCase() + "|" + site.toLowerCase();
        if (seen[key]) continue;
        seen[u.url] = 1;
        seen[key] = 1;
        let snippet = "";
        const own = all(block).filter((n) => !inside(n, a) && !inside(a, n));
        const marked = own.find((n) => attr(n, "data-sncf") !== null && text(n).length >= 20);
        if (marked) {
            snippet = text(marked, (n) => tag(n) === "A" || QUIET_ROLES[attr(n, "role") || ""]);
        } else {
            const addr = site ? new RegExp("^(https?://)?(www\\.)?" + site.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"), "i") : null;
            for (const n of own) {
                const t = tag(n);
                if (t === "CITE" || SILENT[t] || (t !== "DIV" && t !== "SPAN" && t !== "P")) continue;
                if (QUIET_ROLES[attr(n, "role") || ""]) continue;
                const s = text(n);
                if (s.length < 25 || (addr && addr.test(s)) || s === title) continue;
                // The deepest element holding the text: none of its children holds most of it.
                if (kids(n).some((k) => text(k).length >= s.length * 0.8)) continue;
                if (s.length > snippet.length) snippet = s;
            }
        }
        results.push({ title: cut(title, 200), url: u.url, site, snippet: cut(snippet, SNIPPET_MAX) });
    }

    const status = results.length ? "ok" : parsing ? "loading" : notResults();
    return { v: 1, status, ready, url: here, results, summary };
})
