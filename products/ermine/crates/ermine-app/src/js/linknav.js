// Ermine link navigation, page side: lynx's way through a page (`link-select next|prev`,
// `link-follow`; Shift+Down, Shift+Up and Shift+Right by default, Shift+Left is `back`).
// One element at a time is highlighted; the keys move the highlight through the elements
// `f` labels, in document order, and follow it.
//
// The elements are hints.js's (`__ermine_hints.lib.collect`, with the selector of the
// `all` hint group the shell passes, so both features agree), without images and frames
// (they are in `all` for `;i` and frame hints, but are not something to follow) and
// without what sits inside a link or button already on the list (the <img> of an <a>).
// Open shadow roots and same-origin frames are walked as hints walk them; frames of other
// sites are not (the shell calls this file in the top document only).
//
// Cost: the list is built once and kept until the page changes (a MutationObserver on
// the documents and shadow roots it came from marks it stale; a page that mutates all
// the time pays a rebuild per key, which is what one `f` costs) or `CACHE_MS` passes.
// Whether an element can be highlighted (shown, enabled) is asked only of the elements a
// step passes over.
//
// The highlight is a box in a closed shadow root under one element of Ermine's own,
// in the top layer as hints' labels are: nothing on the page's elements changes, the
// layout does not move. It follows its element on scroll and resize, and goes when the
// element leaves the document, the URL changes, the page is hidden, or `clear` (Escape).
//
// Installed under `window.__ermine_linknav` (Ermine's world) after hints.js; every call
// from the shell is prefixed with both files. Every entry point swallows its own errors:
// a page this script does not understand gets no highlight, never a broken key.
(function () {
    if (window.__ermine_linknav) {
        return;
    }

    // A list older than this is built again even without a mutation seen (a frame that
    // navigated, a shadow root attached without a mutation in a watched root).
    const CACHE_MS = 10000;
    // The attributes that can change which elements are candidates.
    const WATCHED_ATTRS = [
        "class", "style", "hidden", "href", "role", "onclick", "tabindex", "disabled",
        "contenteditable", "open", "inert", "aria-hidden", "aria-disabled", "type",
    ];
    // In the `all` hint group, but nothing to step onto unless they act on their own.
    const NOT_TARGETS = new Set(["img", "iframe", "frame", "link"]);
    // An element inside one of these (on the list) is part of it, not a stop of its own.
    const WRAPPER_TAGS = new Set(["a", "button", "summary"]);
    const WRAPPER_ROLES = new Set(["link", "button"]);
    const HOST_CSS =
        "position:fixed;inset:0;width:100vw;height:100vh;max-width:none;max-height:none;" +
        "overflow:visible;pointer-events:none;z-index:2147483647;margin:0;padding:0;" +
        "border:0;background:transparent;color:inherit;display:block;";
    // An amber line between a dark outer ring and a light inner one: one of the two
    // contrasts with any page, light or dark; a faint fill and glow make it findable.
    const BOX_CSS =
        "position:absolute;box-sizing:border-box;pointer-events:none;margin:0;padding:0;" +
        "border:2px solid #ffa000;border-radius:3px;background:rgba(255,160,0,0.12);" +
        "box-shadow:0 0 0 2px rgba(0,0,0,0.85),inset 0 0 0 1px rgba(255,255,255,0.9)," +
        "0 0 10px 3px rgba(255,160,0,0.5);";
    // Room between the element and the box, in CSS px.
    const PAD = 3;

    // --- Pure parts (tested under Node without a DOM: tools/testpages/linknav) ---------

    // Order of two candidates by their chains: the element preceded by the shadow hosts
    // and frame elements it sits in, outermost (in the top document) first. Two chains
    // agree up to some level, and the nodes there are in one root: `cmp` orders those.
    // A host comes before its shadow root's content.
    function chainCompare(ca, cb, cmp) {
        const n = Math.min(ca.length, cb.length);
        for (let i = 0; i < n; i++) {
            if (ca[i] !== cb[i]) {
                return cmp(ca[i], cb[i]);
            }
        }
        return ca.length - cb.length;
    }

    // Where one step lands among `n` candidates in document order: from `cur` (-1: no
    // highlight, or one off screen) in direction `dir` (1 down, -1 up) to the next one
    // `ok(i)` accepts; -1 at the end (lynx stops there). Without `cur` the step starts
    // where the reader is: the first candidate (in `dir` order) that `startOk(i)` (down:
    // in or below the viewport; up: in or above) and `ok(i)` accept, preferring one that
    // is not `pinned(i)` (in a fixed or sticky header or footer).
    function stepIndex(n, cur, dir, ok, startOk, pinned) {
        if (cur >= 0) {
            for (let i = cur + dir; i >= 0 && i < n; i += dir) {
                if (ok(i)) {
                    return i;
                }
            }
            return -1;
        }
        let fallback = -1;
        for (let k = 0; k < n; k++) {
            const i = dir > 0 ? k : n - 1 - k;
            if (!startOk(i) || !ok(i)) {
                continue;
            }
            if (!pinned(i)) {
                return i;
            }
            if (fallback < 0) {
                fallback = i;
            }
        }
        return fallback;
    }

    // --- State ------------------------------------------------------------------------

    // {key, list: [{elem, win}], at, dirty}
    let cache = null;
    // The highlighted element: {elem, win, href (the URL it was chosen on)}.
    let current = null;
    // {host, box}
    let overlay = null;
    // Every host this script made (its own mutations are not the page's).
    const hosts = new WeakSet();
    let observer = null;
    let observing = false;
    // Follows the highlighted element's and the document's size while a box is up.
    let resizer = null;
    let frameRequested = false;
    // [target, type, listener, options] while a highlight is up.
    let listeners = [];

    function lib() {
        const h = window.__ermine_hints;
        return h && h.lib ? h.lib : null;
    }

    function attr(elem, name) {
        return elem.getAttribute ? elem.getAttribute(name) : null;
    }

    function cursorOf(elem, win) {
        try {
            return win.getComputedStyle(elem, null).getPropertyValue("cursor");
        } catch (e) {
            return "";
        }
    }

    // Whether a collected element is a stop of its own (see the top of the file).
    function worthy(L, elem, win) {
        const tag = L.tagName(elem);
        const tabindex = attr(elem, "tabindex");
        const acts = attr(elem, "onclick") !== null || attr(elem, "role") !== null ||
            (tabindex !== null && tabindex !== "-1");
        if (NOT_TARGETS.has(tag)) {
            return acts || (tag === "img" && cursorOf(elem, win) === "pointer");
        }
        if (tag === "a" && attr(elem, "href") === null && !acts) {
            // A named anchor, unless a script made it clickable.
            return cursorOf(elem, win) === "pointer";
        }
        return true;
    }

    function isWrapper(L, elem) {
        if (WRAPPER_TAGS.has(L.tagName(elem))) {
            return true;
        }
        return WRAPPER_ROLES.has(attr(elem, "role"));
    }

    // Inside a link or button that is itself on the list.
    function insideWrapper(L, elem, set) {
        let n = L.composedParent(elem);
        for (let depth = 0; n && depth < 64; depth++) {
            if (set.has(n) && isWrapper(L, n)) {
                return true;
            }
            n = L.composedParent(n);
        }
        return false;
    }

    // The element, preceded by the shadow hosts and frame elements it is in.
    function chainOf(elem) {
        const chain = [];
        let n = elem;
        for (let depth = 0; n && depth < 64; depth++) {
            chain.push(n);
            const root = n.getRootNode ? n.getRootNode() : null;
            if (root && root.host) {
                n = root.host;
                continue;
            }
            let fe = null;
            try {
                const w = root && root.defaultView;
                fe = w && w !== window ? w.frameElement : null;
            } catch (e) {
                fe = null;
            }
            n = fe;
        }
        return chain.reverse();
    }

    // hints.js collects a root's selector matches, then its pointer-cursor elements, then
    // its shadow roots' and frames'; a step needs document order across all of them. One
    // walk of each root involved gives every node its position there.
    function sortComposed(list) {
        const index = new Map();
        const indexed = new Set();
        function pos(node) {
            const root = node.getRootNode ? node.getRootNode() : null;
            if (root && !indexed.has(root)) {
                indexed.add(root);
                let i = 0;
                for (const el of root.querySelectorAll("*")) {
                    index.set(el, i++);
                }
            }
            const p = index.get(node);
            return p === undefined ? -1 : p;
        }
        const chains = new Map();
        for (const c of list) {
            chains.set(c, chainOf(c.elem));
        }
        list.sort(function (a, b) {
            return chainCompare(chains.get(a), chains.get(b), function (x, y) {
                return pos(x) - pos(y);
            });
        });
        return list;
    }

    function build(L, selector, extra) {
        const found = L.collect(selector, extra, null);
        const kept = [];
        for (const f of found) {
            if (!hosts.has(f.elem) && worthy(L, f.elem, f.win)) {
                kept.push({elem: f.elem, win: f.win});
            }
        }
        const set = new Set(kept.map(function (c) {
            return c.elem;
        }));
        const list = kept.filter(function (c) {
            return !insideWrapper(L, c.elem, set);
        });
        return sortComposed(list);
    }

    function candidates(L, selector, extra) {
        const key = selector + "\u0000" + String(extra);
        const now = Date.now();
        if (cache && cache.key === key && !cache.dirty && now - cache.at < CACHE_MS) {
            return cache.list;
        }
        const list = build(L, selector, extra);
        cache = {key: key, list: list, at: now, dirty: false};
        watch(list);
        return list;
    }

    // --- Watching the page --------------------------------------------------------------

    function ours(record) {
        if (hosts.has(record.target)) {
            return true;
        }
        if (record.type !== "childList") {
            return false;
        }
        const nodes = Array.from(record.addedNodes || []).concat(
            Array.from(record.removedNodes || []));
        return nodes.length > 0 && nodes.every(function (n) {
            return hosts.has(n);
        });
    }

    function onMutations(records) {
        if (records.every(ours)) {
            return;
        }
        if (cache) {
            cache.dirty = true;
        }
        if (current) {
            schedule();
        } else {
            unobserve();
        }
    }

    function unobserve() {
        if (observer && observing) {
            observer.disconnect();
        }
        observing = false;
    }

    // Watch the documents and shadow roots the candidates are in (and the top document):
    // a change there makes the list stale and may take the highlighted element away.
    function watch(list) {
        if (typeof MutationObserver !== "function") {
            return;
        }
        unobserve();
        if (!observer) {
            observer = new MutationObserver(onMutations);
        }
        const roots = new Set([document]);
        for (const c of list) {
            const r = c.elem.getRootNode ? c.elem.getRootNode() : null;
            if (r) {
                roots.add(r);
            }
        }
        const opts = {
            childList: true, subtree: true, attributes: true, attributeFilter: WATCHED_ATTRS,
        };
        for (const r of roots) {
            try {
                observer.observe(r, opts);
            } catch (e) {
                // Not observable: the expiry rebuilds the list in time.
            }
        }
        observing = true;
    }

    function listen(target, type, fn, opts) {
        try {
            target.addEventListener(type, fn, opts);
            listeners.push([target, type, fn, opts]);
        } catch (e) {
            // A window that went away: nothing to follow there.
        }
    }

    function unlisten() {
        for (const [target, type, fn, opts] of listeners) {
            try {
                target.removeEventListener(type, fn, opts);
            } catch (e) {
                // Gone with its window.
            }
        }
        listeners = [];
    }

    function schedule() {
        if (frameRequested) {
            return;
        }
        frameRequested = true;
        const run = function () {
            frameRequested = false;
            try {
                place();
            } catch (e) {
                clear();
            }
        };
        if (typeof requestAnimationFrame === "function") {
            requestAnimationFrame(run);
        } else {
            setTimeout(run, 16);
        }
    }

    function listenWhileShown(win, elem) {
        unlisten();
        const opts = {capture: true, passive: true};
        listen(window, "scroll", schedule, opts);
        listen(window, "resize", schedule, opts);
        listen(window, "pagehide", clear, opts);
        if (win && win !== window) {
            listen(win, "scroll", schedule, opts);
            listen(win, "resize", schedule, opts);
        }
        // Layout that moves without a scroll or a watched mutation (an image loading
        // above the element changes the document's size, not its tree).
        if (typeof ResizeObserver === "function") {
            try {
                if (!resizer) {
                    resizer = new ResizeObserver(schedule);
                }
                resizer.disconnect();
                resizer.observe(document.documentElement);
                resizer.observe(elem);
            } catch (e) {
                // Scroll and mutations still move the box.
            }
        }
    }

    // --- The highlight ------------------------------------------------------------------

    function ensureOverlay() {
        if (overlay && overlay.host.isConnected) {
            return overlay;
        }
        const host = document.createElement("div");
        hosts.add(host);
        host.style.cssText = HOST_CSS;
        // Decoration: nothing for a screen reader to announce.
        host.setAttribute("aria-hidden", "true");
        if (typeof host.showPopover === "function") {
            host.setAttribute("popover", "manual");
        }
        const root = host.attachShadow({mode: "closed"});
        const box = document.createElement("div");
        box.style.cssText = BOX_CSS;
        root.appendChild(box);
        (document.documentElement || document.body).appendChild(host);
        overlay = {host: host, box: box};
        return overlay;
    }

    // Last in the top layer (again: a dialog opened since would be above it).
    function raise() {
        const host = overlay && overlay.host;
        if (!host || typeof host.showPopover !== "function") {
            return;
        }
        try {
            if (host.matches(":popover-open")) {
                host.hidePopover();
            }
            host.showPopover();
        } catch (e) {
            // Not connected or not a popover: the z-index applies.
        }
    }

    // Whether the highlighted element is still the one to show.
    function alive(L) {
        return !!(current && current.elem.isConnected && location.href === current.href &&
            L.isRendered(current.elem, current.win));
    }

    function place() {
        if (!current) {
            return;
        }
        const L = lib();
        if (!L || !alive(L)) {
            clear();
            return;
        }
        const r = L.elemRect(current.elem, L.frameOffset(current.win));
        const o = ensureOverlay();
        o.box.style.left = (r.x - PAD) + "px";
        o.box.style.top = (r.y - PAD) + "px";
        o.box.style.width = (r.width + 2 * PAD) + "px";
        o.box.style.height = (r.height + 2 * PAD) + "px";
    }

    function rectOf(L, c) {
        return L.elemRect(c.elem, L.frameOffset(c.win));
    }

    function offScreen(L, c) {
        const r = rectOf(L, c);
        return r.y + r.height <= 0 || r.y >= window.innerHeight ||
            r.x + r.width <= 0 || r.x >= window.innerWidth;
    }

    // Can be highlighted: in the document, enabled, rendered with more than a pixel
    // (screen-reader-only text is clipped to one), not parked where no scroll reaches.
    function usable(L, c) {
        const e = c.elem;
        if (!e.isConnected) {
            return false;
        }
        try {
            if (e.matches(":disabled")) {
                return false;
            }
        } catch (err) {
            // No :disabled: the attribute below still counts.
        }
        if (e.disabled === true || attr(e, "aria-disabled") === "true") {
            return false;
        }
        if (!L.isRendered(e, c.win)) {
            return false;
        }
        const r = e.getBoundingClientRect();
        if (r.width <= 1 && r.height <= 1) {
            return false;
        }
        const w = c.win;
        return !(r.right + (w.scrollX || 0) <= 0 || r.bottom + (w.scrollY || 0) <= 0);
    }

    // In a fixed or sticky box (a header or footer that stays on screen).
    function pinned(L, c) {
        let n = c.elem;
        for (let depth = 0; n && depth < 64; depth++) {
            let p = "";
            try {
                p = c.win.getComputedStyle(n, null).getPropertyValue("position");
            } catch (e) {
                p = "";
            }
            if (p === "fixed" || p === "sticky") {
                return true;
            }
            n = L.composedParent(n);
        }
        return false;
    }

    // The keyboard focus is in a text field (through open shadow roots and same-origin
    // frames): Shift+arrows select text there. The shell leaves those keys to the page
    // when Chromium says so; this is the same check, page side, for a call that comes
    // anyway (`:link-select` typed, a binding of the user's).
    function fieldFocused(L) {
        let a = document.activeElement;
        for (let depth = 0; a && depth < 32; depth++) {
            if (a.shadowRoot && a.shadowRoot.activeElement) {
                a = a.shadowRoot.activeElement;
                continue;
            }
            const tag = L.tagName(a);
            if (tag === "iframe" || tag === "frame") {
                let inner = null;
                try {
                    inner = a.contentDocument ? a.contentDocument.activeElement : null;
                } catch (e) {
                    inner = null;
                }
                if (!inner) {
                    return false;
                }
                a = inner;
                continue;
            }
            break;
        }
        return !!a && (L.isEditable(a) || a.isContentEditable === true);
    }

    function select(L, c) {
        current = {elem: c.elem, win: c.win, href: location.href};
        const r = rectOf(L, c);
        if (r.y < 0 || r.y + r.height > window.innerHeight || r.x < 0 ||
                r.x + r.width > window.innerWidth) {
            try {
                c.elem.scrollIntoView({block: "nearest", inline: "nearest"});
            } catch (e) {
                c.elem.scrollIntoView(false);
            }
        }
        listenWhileShown(c.win, c.elem);
        if (!observing && cache) {
            watch(cache.list);
        }
        place();
        raise();
    }

    // --- Entry points (the shell's calls) ---------------------------------------------

    // Move the highlight `count` steps in `dir` (1 next, -1 previous) through the
    // elements of `selector` (+ `extra`, hints.js's pointer-cursor rule). Answers {n:
    // candidates, at: the highlighted index (-1 none), moved: steps taken, end: stopped at
    // the end}, {field: true} when a text field has the focus (nothing done), or null.
    function step(dir, count, selector, extra) {
        try {
            const L = lib();
            if (!L) {
                return null;
            }
            if (fieldFocused(L)) {
                return {field: true};
            }
            if (current && !(current.elem.isConnected && location.href === current.href)) {
                clear();
            }
            const list = candidates(L, selector, extra);
            let cur = current ? list.findIndex(function (c) {
                return c.elem === current.elem;
            }) : -1;
            // A highlight scrolled out of sight: start again where the reader is.
            if (cur >= 0 && offScreen(L, list[cur])) {
                cur = -1;
            }
            const memo = new Map();
            const ok = function (i) {
                if (!memo.has(i)) {
                    memo.set(i, usable(L, list[i]));
                }
                return memo.get(i);
            };
            const d = dir < 0 ? -1 : 1;
            const startOk = function (i) {
                const r = rectOf(L, list[i]);
                return d > 0 ? r.y + r.height > 0 : r.y < window.innerHeight;
            };
            const scrolled = (window.scrollY || 0) > 0;
            const pin = function (i) {
                return scrolled && pinned(L, list[i]);
            };
            let at = cur;
            let moved = 0;
            let end = false;
            for (let k = 0; k < Math.max(1, count | 0); k++) {
                const next = stepIndex(list.length, at, d, ok, startOk, pin);
                if (next < 0) {
                    end = true;
                    break;
                }
                at = next;
                moved++;
            }
            if (moved > 0) {
                select(L, list[at]);
            }
            return {n: list.length, at: current ? at : -1, moved: moved, end: end};
        } catch (e) {
            return null;
        }
    }

    // `link-follow`: the highlighted element's description (hints.js `describe`) and,
    // unless it is a text field (focused instead), where to click it now (`prepareElem`:
    // scrolled into view, topmost or not). null without a highlight.
    function follow() {
        try {
            const L = lib();
            if (!L || !current) {
                return null;
            }
            if (!current.elem.isConnected || location.href !== current.href) {
                clear();
                return null;
            }
            const d = L.describe(current.elem);
            if (!d.editable) {
                d.point = L.prepareElem(current.elem);
            }
            place();
            return d;
        } catch (e) {
            return null;
        }
    }

    // The follow fallbacks, as hints.js has them for a hinted element.
    function focus() {
        try {
            const L = lib();
            return !!(L && current && L.focusElem(current.elem));
        } catch (e) {
            return false;
        }
    }

    function click() {
        try {
            if (!current) {
                return false;
            }
            const elem = current.elem;
            if (typeof elem.focus === "function") {
                elem.focus();
            }
            elem.click();
            return true;
        } catch (e) {
            return false;
        }
    }

    // Remove the highlight (Escape); answers whether there was one.
    function clear() {
        const had = !!current;
        current = null;
        unlisten();
        if (resizer) {
            try {
                resizer.disconnect();
            } catch (e) {
                // Nothing observed.
            }
        }
        if (overlay) {
            try {
                overlay.host.remove();
            } catch (e) {
                // Already gone with its document.
            }
            overlay = null;
        }
        if (cache && cache.dirty) {
            unobserve();
        }
        return had;
    }

    // The highlighted element (tests, and the shell's debug log), or null.
    function highlighted() {
        return current ? current.elem : null;
    }

    window.__ermine_linknav = {
        step: step,
        follow: follow,
        focus: focus,
        click: click,
        clear: clear,
        highlighted: highlighted,
        pure: {chainCompare: chainCompare, stepIndex: stepIndex},
    };
})();
