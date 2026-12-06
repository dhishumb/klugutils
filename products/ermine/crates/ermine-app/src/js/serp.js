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
// - answer blocks (3.11.0, `answers`; real pages, a scratch profile, 6 December 2026):
//   the parts of the results' column and of the side panel (`#rhs`) that hold no result,
//   no overview, no skipped block and no advert, each counted once the parser is past
//   it. Out of sight is left out: `hidden`, `display: none`, `aria-hidden` (not `ahbak`),
//   a tab panel whose tab (`aria-labelledby`) is not `aria-selected`; so are tabs,
//   buttons, dialogs, form fields and the words a box says about itself ("Feedback",
//   "Disclaimer", "Loading", "Something went wrong", "Try again"). In each part: the
//   weather box by the ids Google has kept for years (`wob_tm`, `wob_ttm`, `wob_dc`,
//   `wob_pp`, `wob_hm`, `wob_ws`, `wob_dts`, `wob_dp`; the two temperatures told apart by
//   their values) as facts and a table of the days ahead (an icon's `alt` is its
//   conditions); a knowledge panel (a `data-attrid` `title`, or `kc:/…` rows) as its
//   `description` (text, with the page it quotes) and its `Label: value` rows (`kc:/`,
//   `ss:/`, `hw:/` attrids, `data-local-attribute`, `data-md`) as facts; every visible
//   outermost `<table>` (or `role=table|grid`): a header row of `th`/`columnheader`
//   cells (a cell's shorter label: `MP` beside its spoken "Matches played"), its rows'
//   cells line by line joined with ` · `, columns empty everywhere dropped, a column of
//   numbers keeping the number of a cell that adds a note ("UEFA Champions League group
//   stage 1"), the same rows twice once; a table whose cells hold tables (match cards) is
//   a row per inner table, its lines the cells; titled by its caption or `aria-label`, a
//   panel row's label ("Hours:"), else the heading before it. 3.11.1: a table whose rows
//   another holds too (the five-row copy of the standings beside its `inert` full
//   expansion) goes, whichever comes first; a table a button controls (`aria-controls`,
//   not expanded) outside an `inert` block is marked `more`, and since 3.11.2 so is one
//   followed, before the next heading or table, by a scripted "See more"/"Show all" (a
//   link or button with no address: a day's match list, its other games not in the
//   page; never clicked). 3.11.2: the AI Overview's parts (`data-subtree` `aimc`, `mfc`,
//   `mul`, `data-aim`, `data-attrid` `SrpGenSumSummary`) are never boxes, also where its
//   block was not found from its heading. One game's card outside a
//   table (two outermost `data-df-team-mid` teams, what joins them, the heading before
//   them: "NFL · tomorrow, 8:15 PM") is facts Game and When, several a table; a short box before the
//   first result with a heading (a clock, a converter) as text, its first line the
//   title, a line that is all one link left out, mostly links (a carousel) not one. Any
//   error in this part is no answer, never a broken page.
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

    // A result's block: the largest ancestor holding no other result.
    const blockOf = (a) => {
        let block = a;
        for (;;) {
            const p = up(block);
            if (!p || p === root || p === document.body) break;
            if (anchors.some((o) => o !== a && inside(o, p) && !inside(o, a))) break;
            block = p;
        }
        return block;
    };

    // ---- answer blocks (3.11.0) ---------------------------------------------------------
    // What the page answers above the results, read as information: a table, a list,
    // label and value facts, or a few lines of text. Any failure is no answer, never a
    // broken results page.
    const answers = (() => {
        try {
            return readAnswers();
        } catch (_) {
            return [];
        }
    })();

    function readAnswers() {
        const ANSWERS_MAX = 4;
        const ROWS_MAX = 40;
        const COLS_MAX = 12;
        const CELL_MAX = 120;
        const LINES_MAX = 12;
        const TEXT_MAX = 600;
        const blocks = anchors.map(blockOf);
        // Out of sight: `hidden`, `display: none`, `aria-hidden` (not the collapsed
        // overview's), or a tab panel whose tab is not the selected one.
        const hid = new Map();
        const concealed = (n) => {
            if (!n || n === document.body) return false;
            if (hid.has(n)) return hid.get(n);
            let out = attr(n, "hidden") !== null || hidden(n) || /display\s*:\s*none/i.test(attr(n, "style") || "");
            if (!out && attr(n, "role") === "tabpanel") {
                const id = attr(n, "aria-labelledby");
                const t = id && document.getElementById(id);
                out = !!t && attr(t, "aria-selected") === "false";
            }
            out = out || concealed(up(n));
            hid.set(n, out);
            return out;
        };
        const TABS = { tab: 1, tablist: 1 };
        const TD = { TD: 1, TH: 1 };
        const mute = (n) => quiet(n) || TABS[attr(n, "role") || ""] || concealed(n);
        // `n`'s text line by line (block elements break lines), out-of-sight and
        // control parts left out.
        const linesOf = (n) => {
            const out = [];
            let line = "";
            const flush = () => {
                const s = squash(line);
                if (s) out.push(s);
                line = "";
            };
            const walk = (m) => {
                for (const c of Array.prototype.slice.call(m.childNodes || [])) {
                    if (c.nodeType === 3) {
                        line += c.nodeValue || "";
                        continue;
                    }
                    if (c.nodeType !== 1 || mute(c)) continue;
                    const brk = BLOCK[tag(c)] || TD[tag(c)] || attr(c, "role") === "heading";
                    if (brk) flush();
                    walk(c);
                    if (brk) flush();
                }
            };
            walk(n);
            flush();
            return out;
        };
        // Words a box says about itself, not information.
        const NOISE = /^(feedback|share|disclaimer|loading\.*|something went wrong\.?|try again|more|see more|show more|show less|learn more|more info|about this result|\+\s*\d+|·)$/i;
        const kept = (lines) =>
            lines
                .map((l) =>
                    l
                        .split(/\s+·\s+/)
                        .filter((p) => !NOISE.test(p))
                        .join(" · ")
                        .replace(/^[\s·]+|[\s·]+$/g, ""),
                )
                .filter((l) => l && !NOISE.test(l));
        const isHead = (n) => (isHeadingTag(n) || attr(n, "role") === "heading") && !concealed(n);

        // ---- where answers are: the parts of the results' column (and the side panel)
        // that hold no result, no overview, no skipped block ("People also ask") and no
        // advert, largest first.
        const holds = (n, set) => set.some((b) => inside(b, n));
        const within = (n, set) => set.some((b) => inside(n, b));
        const rhs = document.getElementById("rhs");
        const roots = [root];
        if (rhs && !inside(rhs, root) && !inside(root, rhs)) roots.push(rhs);
        const boxes = [];
        const aiParts = all(document.body).filter(
            (n) =>
                /^(aimc|mfc|mul)$/.test(attr(n, "data-subtree") || "") ||
                attr(n, "data-attrid") === "SrpGenSumSummary" ||
                attr(n, "data-aim") !== null,
        );
        const visit = (n) => {
            if (SILENT[tag(n)] || FIELDS[tag(n)]) return;
            if (within(n, blocks) || within(n, skipped)) return;
            if (overviewBox && inside(n, overviewBox)) return;
            // The AI Overview's own content where its block was not found from its
            // heading (3.11.2: an AI Mode reply's table of the day's games).
            if (within(n, aiParts)) return;
            if (AD_IDS[attr(n, "id") || ""] || attr(n, "data-text-ad") !== null) return;
            if (/^(ads|sponsored)\b/i.test(attr(n, "aria-label") || "")) return;
            if (tag(n) === "G-SCROLLING-CAROUSEL" || concealed(n)) return;
            if (
                holds(n, blocks) ||
                holds(n, skipped) ||
                holds(n, aiParts) ||
                (overviewBox && inside(overviewBox, n))
            ) {
                for (const c of kids(n)) visit(c);
                return;
            }
            if (!parsing || closed(n)) boxes.push(n);
        };
        for (const r of roots) for (const c of kids(r)) visit(c);
        const firstResult = anchors.find((a) => !excluded(a) && !(overviewBox && inside(a, overviewBox)));
        // Before the first result in document order.
        const before = (n) => {
            if (!firstResult) return true;
            const order = all(document.body);
            return order.indexOf(n) < order.indexOf(firstResult);
        };

        const out = [];
        // Gathered in page order, a table with its rows' keys (a copy of another table's
        // rows is dropped at the end, whichever came first), then capped.
        const add = (a, keys) => {
            if (out.length < ANSWERS_MAX * 2) out.push({ a, keys: keys || null });
        };
        const clip = (s) => cut(squash(s), CELL_MAX);

        // ---- the weather box: Google's `wob_*` ids (the same for many years)
        const weather = (box) => {
            const els = all(box);
            const id = (k) => els.find((n) => attr(n, "id") === k);
            const said = (k) => {
                const n = id(k);
                return n ? squash(text(n)) : "";
            };
            const tm = said("wob_tm");
            if (!tm) return false;
            // Two units side by side (one shown by the page's style): which is which.
            const both = (a, b) => {
                const x = parseFloat(a);
                const y = parseFloat(b);
                if (!isFinite(x)) return "";
                if (!isFinite(y)) return a + "°";
                if (Math.abs(((x - 32) * 5) / 9 - y) <= 1.5) return `${a}°F (${b}°C)`;
                if (Math.abs((x * 9) / 5 + 32 - y) <= 1.5) return `${a}°C (${b}°F)`;
                return a + "°";
            };
            const facts = [];
            const fact = (l, v) => {
                if (squash(v)) facts.push([l, clip(v)]);
            };
            fact("Temperature", both(tm, said("wob_ttm")));
            fact("Conditions", said("wob_dc"));
            fact("Precipitation", said("wob_pp"));
            fact("Humidity", said("wob_hm"));
            const ws = said("wob_ws");
            const tws = said("wob_tws");
            fact("Wind", ws && tws ? `${ws} (${tws})` : ws || tws);
            fact("As of", said("wob_dts"));
            const place = said("wob_loc");
            if (facts.length) add({ kind: "facts", title: place || "Weather", facts });
            // The days ahead: day, conditions (the icon's words), high, low.
            const days = id("wob_dp");
            const rows = [];
            for (const d of days ? kids(days) : []) {
                const nums = all(d).filter((n) => tag(n) === "SPAN" && /^-?\d+$/.test(squash(text(n))));
                const name = all(d).find((n) => attr(n, "aria-label") && !kids(n).length);
                const img = all(d).find((n) => tag(n) === "IMG" && attr(n, "alt"));
                if (!name || nums.length < 4) continue;
                const v = nums.map((n) => squash(text(n)));
                rows.push([squash(attr(name, "aria-label")), img ? clip(attr(img, "alt")) : "", both(v[0], v[1]), both(v[2], v[3])]);
            }
            if (rows.length) add({ kind: "table", title: "Forecast", columns: ["Day", "Conditions", "High", "Low"], rows });
            return true;
        };

        // ---- tables: a header row (`th`, `columnheader`) and rows of cells; a table
        // whose cells hold tables (a grid of match cards) is one row per inner table, its
        // lines the row's cells.
        const tableOf = (n) => {
            for (let p = up(n); p; p = up(p)) if (tag(p) === "TABLE" || /^(table|grid)$/.test(attr(p, "role") || "")) return p;
            return null;
        };
        const isTable = (n) => tag(n) === "TABLE" || /^(table|grid)$/.test(attr(n, "role") || "");
        const rowsOf = (t) => all(t).filter((n) => (tag(n) === "TR" || attr(n, "role") === "row") && tableOf(n) === t);
        const cellsOf = (r) =>
            kids(r).filter((c) => TD[tag(c)] || /^(cell|gridcell|columnheader|rowheader)$/.test(attr(c, "role") || ""));
        const isHeadCell = (c) => tag(c) === "TH" || attr(c, "role") === "columnheader";
        // A header cell's label: the shorter of what it says and what it shows (`MP`
        // beside its spoken `Matches played`).
        const headText = (c) => {
            const said = kept(linesOf(c)).join(" ");
            const visual = all(c)
                .filter((n) => attr(n, "aria-hidden") === "true")
                .map((n) => squash(text(n)))
                .filter(Boolean)
                .join(" ");
            const pick = [said, visual].filter(Boolean).sort((a, b) => a.length - b.length)[0];
            return clip(pick || "");
        };
        const cellText = (c) => clip(kept(linesOf(c)).join(" · "));
        const NUM = /^[-+−]?\d[\d.,]*%?$/;
        const titleFor = (t, box) => {
            const cap = all(t).find((n) => tag(n) === "CAPTION");
            const label = (cap && squash(text(cap))) || squash(attr(t, "aria-label"));
            // A panel row's label before it ("Hours:").
            let row = "";
            for (let p = up(t), i = 0; p && i < 8 && !row; p = up(p), i++) {
                const m = /^(.{1,30}?)\s*:$/.exec(kept(linesOf(p))[0] || "");
                if (m) row = m[1];
                if (p === box) break;
            }
            if (row) return [row, label].filter((s, i, a) => s && a.indexOf(s) === i).join(" · ");
            const order = all(box);
            const at = order.indexOf(t);
            let head = "";
            for (let i = at - 1; i >= 0; i--) {
                if (isHead(order[i]) && !inside(t, order[i])) {
                    head = kept(linesOf(order[i])).join(" ");
                    if (head) break;
                }
            }
            return [head, label].filter((s, i, a) => s && a.indexOf(s) === i).join(" · ");
        };
        const table = (t, box) => {
            let columns = [];
            let rows = [];
            const cells = rowsOf(t).map(cellsOf);
            const nested = cells.some((r) => r.some((c) => all(c).some((n) => n !== c && isTable(n))));
            if (nested) {
                // Cards: each innermost table is a row.
                const cards = all(t).filter((n) => n !== t && isTable(n) && !all(n).some((m) => m !== n && isTable(m)));
                for (const c of cards) {
                    if (concealed(c)) continue;
                    const r = kept(linesOf(c)).map(clip);
                    if (r.length) rows.push(r.slice(0, COLS_MAX));
                }
            } else {
                let start = 0;
                if (cells.length && cells[0].length && cells[0].every(isHeadCell)) {
                    columns = cells[0].map(headText);
                    start = 1;
                }
                for (const r of cells.slice(start)) {
                    const row = r.filter((c) => !concealed(c) || attr(c, "aria-hidden") === "true").map((c) => (concealed(c) ? "" : cellText(c)));
                    if (row.some(Boolean)) rows.push(row);
                }
                // Columns empty in every row (and the header) go.
                const width = Math.max(columns.length, ...rows.map((r) => r.length));
                const keep = [];
                for (let i = 0; i < width; i++) if (columns[i] || rows.some((r) => r[i])) keep.push(i);
                columns = columns.length ? keep.map((i) => columns[i] || "") : [];
                rows = rows.map((r) => keep.map((i) => r[i] || ""));
                // A column of numbers: a cell that adds a note before its number keeps
                // the number (a rank with its qualification zone's name).
                for (let i = 0; i < keep.length; i++) {
                    const vals = rows.map((r) => r[i]).filter(Boolean);
                    if (vals.filter((v) => NUM.test(v)).length * 10 < vals.length * 6) continue;
                    for (const r of rows) {
                        const m = /(?:^|[\s·])([-+−]?\d[\d.,]*%?)$/.exec(r[i] || "");
                        if (m && !NUM.test(r[i])) r[i] = m[1];
                    }
                }
                columns = columns.slice(0, COLS_MAX);
                rows = rows.map((r) => r.slice(0, COLS_MAX));
            }
            rows = rows.slice(0, ROWS_MAX);
            if (!rows.length || (rows.length < 2 && !columns.length)) return;
            const a = { kind: "table", title: clip(titleFor(t, box)), rows };
            if (columns.some(Boolean)) a.columns = columns;
            // A table the page can show more of (a "More standings" button controls a
            // block holding it; the fuller copy, kept `inert` until then, may not be in
            // the page yet): its client knows more may follow.
            if (!inert(t) && (controlled(t) || seeMore(t, box))) a.more = true;
            add(a, rows.map((r) => r.join("\u0001")));
        };
        const inert = (n) => {
            for (let p = n; p && p !== document.body; p = up(p)) if (attr(p, "inert") !== null) return true;
            return false;
        };
        const controllers = all(document.body).filter(
            (n) =>
                attr(n, "aria-controls") &&
                (attr(n, "role") === "button" || tag(n) === "BUTTON") &&
                attr(n, "aria-expanded") !== "true",
        );
        const controlled = (t) =>
            controllers.some((c) => {
                const el = document.getElementById(attr(c, "aria-controls"));
                return !!el && inside(t, el) && !inside(c, t);
            });
        // 3.11.2: a scripted "See more" after the table in its box (a link or button
        // with no address: the rest of a Sunday's games are behind it, not in the page).
        // Never clicked.
        const MORE = /^(see|show|view) (more|all)\b|^more\b/i;
        // Only the table's own: the search stops at the next heading or table.
        const seeMore = (t, box) => {
            const order = all(box);
            for (let i = order.indexOf(t) + 1; i < order.length; i++) {
                const n = order[i];
                if (inside(n, t) || concealed(n)) continue;
                if (isHead(n) || isTable(n)) return false;
                const control = /^(link|button)$/.test(attr(n, "role") || "") || tag(n) === "BUTTON";
                if (control && !attr(n, "href") && (MORE.test(squash(attr(n, "aria-label"))) || MORE.test(squash(text(n)))))
                    return true;
            }
            return false;
        };

        // ---- a knowledge panel (it has a `data-attrid` `title`, or `kc:/…` rows): its
        // description (with the page it quotes) and its `Label: value` rows (`data-attrid`
        // `kc:/…`, `ss:/…`, `hw:/…`, a place's `data-local-attribute`, a module's
        // `data-md`), each read as the page words it ("Height: 984′, 1,083′ to tip").
        const FACT = /^([^:]{1,40}?)\s*:\s*(.+)$/;
        const panel = (box) => {
            const els = all(box);
            const kp = /^(kc|ss|hw):\//;
            const titleEl = els.find((n) => attr(n, "data-attrid") === "title");
            if (!titleEl && !els.some((n) => kp.test(attr(n, "data-attrid") || ""))) return false;
            const title = titleEl ? clip(text(titleEl)) : "";
            let found = false;
            const desc = els.find((n) => attr(n, "data-attrid") === "description" && !concealed(n));
            if (desc) {
                const link = all(desc)
                    .filter((n) => tag(n) === "A" && target(n))
                    .pop();
                const u = link && target(link);
                const words = squash(text(desc, (n) => isHeadingTag(n) || n === link || mute(n)));
                if (words.length >= 20) {
                    const a = { kind: "text", title, text: cut(words, TEXT_MAX * 2) };
                    // Its link: an address, or Google's redirect as the page has it.
                    if (u) a.source = { title: squash(text(link)) || u.host, url: u.url, site: u.real ? u.host : squash(text(link)) };
                    add(a);
                    found = true;
                }
            }
            // Cheap first: a colon early in its words.
            const early = (n) => {
                const at = squash(text(n)).indexOf(":");
                return at > 0 && at <= 42;
            };
            const said = new Map();
            const rows = els.filter((n) => {
                if (!(kp.test(attr(n, "data-attrid") || "") || attr(n, "data-local-attribute") !== null || attr(n, "data-md") !== null))
                    return false;
                if (!early(n) || concealed(n)) return false;
                const s = kept(linesOf(n)).join(" ");
                said.set(n, s);
                return FACT.test(s);
            });
            const got = [];
            for (const n of rows) {
                if (rows.some((o) => o !== n && inside(n, o))) continue;
                const m = FACT.exec(said.get(n));
                if (!got.some((f) => f[0] === m[1])) got.push([clip(m[1]), clip(m[2])]);
            }
            if (got.length >= 2) {
                add({ kind: "facts", title, facts: got.slice(0, 24) });
                found = true;
            }
            return found;
        };

        // ---- match cards outside a table (one game: "NFL · tomorrow, 8:15 PM", two
        // teams): each team is the outermost element with `data-df-team-mid` (its name,
        // record or score, a connecting "at"); a card is two of them. One card is facts
        // (Game, When), more a table (When, Game). Titled by the heading before the
        // first card ("NFL · Week 13 of 18": its label and its words).
        const matches = (box) => {
            const els = all(box);
            const marked = els.filter((n) => attr(n, "data-df-team-mid") !== null && !concealed(n) && !tableOf(n));
            const teams = marked.filter((n) => !marked.some((o) => o !== n && inside(n, o)));
            if (teams.length < 2 || teams.length % 2) return false;
            const said = (n) =>
                [squash(attr(n, "aria-label")), kept(linesOf(n)).join(" ")].filter((s, i, a) => s && a.indexOf(s) === i);
            const order = all(box);
            // The nearest heading before element `n` (and before index `from`).
            const headBefore = (from) => {
                for (let i = from - 1; i >= 0; i--) if (isHead(order[i])) return i;
                return -1;
            };
            const cards = [];
            for (let i = 0; i < teams.length; i += 2) {
                const a = teams[i];
                const b = teams[i + 1];
                // The two teams and what joins them ("at", a score).
                let card = up(a);
                while (card && card !== box && !inside(b, card)) card = up(card);
                if (!card) return false;
                // The card's own heading ("NFL · tomorrow, 8:15 PM").
                const h = headBefore(order.indexOf(a));
                cards.push({
                    game: kept(linesOf(card)).join(" "),
                    when: h >= 0 && !inside(order[h], card) ? kept(linesOf(order[h])).join(" ") : "",
                    head: h,
                });
            }
            if (!cards.every((c) => c.game)) return false;
            // The block's heading, before the first card's ("NFL · Week 13 of 18").
            const t = cards[0].head >= 0 ? headBefore(cards[0].head) : -1;
            const title = t >= 0 ? said(order[t]).join(" · ") : "";
            // "NFL · tomorrow, 8:15 PM" under "NFL · Week 13 of 18": the time.
            const words = title.split(" · ");
            const when = (c) =>
                c.when
                    .split(/\s+·\s+/)
                    .filter((p) => words.indexOf(p) < 0)
                    .join(" · ");
            if (cards.length === 1) {
                const facts = [["Game", clip(cards[0].game)]];
                if (when(cards[0])) facts.push(["When", clip(when(cards[0]))]);
                add({ kind: "facts", title: clip(title), facts });
            } else {
                const rows = cards.map((c) => [clip(when(c)), clip(c.game)]);
                add({ kind: "table", title: clip(title), columns: ["When", "Game"], rows }, rows.map((r) => r.join("\u0001")));
            }
            return true;
        };

        // ---- a short box before the results: its heading and a few lines (a clock, a
        // conversion). Mostly links (a carousel of pages) is not one.
        const short = (box) => {
            if (!before(box)) return;
            const head = all(box).find(isHead);
            if (!head) return;
            const links = all(box).filter((n) => tag(n) === "A");
            const linked = links.reduce((k, a) => k + text(a).length, 0);
            const total = kept(linesOf(box)).join(" ").length;
            // A line that is all one link is a way elsewhere ("Analyze USD/EUR").
            const ways = links.map((a) => squash(text(a)));
            const lines = kept(linesOf(box)).filter((l, i) => i === 0 || ways.indexOf(l) < 0);
            if (lines.length < 2 || lines.length > LINES_MAX || total > TEXT_MAX || linked * 2 > total) return;
            add({ kind: "text", title: clip(lines[0]), text: lines.slice(1).join("\n") });
        };

        for (const box of boxes) {
            if (out.length >= ANSWERS_MAX * 2) break;
            if (weather(box)) continue;
            const known = panel(box);
            const tables = all(box).filter((n) => isTable(n) && !tableOf(n) && !concealed(n));
            for (const t of tables) table(t, box);
            if (!known && !tables.length && !matches(box)) short(box);
        }
        // A table whose rows another table holds too (a short copy of the standings)
        // goes; of two the same, the first stays.
        const holdsAll = (big, small) => small.keys.every((k) => big.keys.indexOf(k) >= 0);
        return out
            .filter(
                (x, i) =>
                    !x.keys ||
                    !out.some(
                        (y, j) => y !== x && y.keys && holdsAll(y, x) && (y.keys.length > x.keys.length || j < i),
                    ),
            )
            .map((x) => x.a)
            .slice(0, ANSWERS_MAX);
    }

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
        const block = blockOf(a);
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
    return { v: 1, status, ready, url: here, results, summary, answers: status === "ok" ? answers : [] };
})
