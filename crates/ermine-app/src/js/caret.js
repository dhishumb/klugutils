// Ermine caret mode, page side. Built on the DOM Selection API: `Selection.modify` moves
// or extends the selection by character, word, line, paragraph or boundary, and a drawn
// caret follows the focus point (a collapsed selection is invisible). Installed under
// `window.__ermine_caret`; the shell prefixes every call with this file (idempotent guard).
//
// Caret mode works in one document at a time: this one or a same-origin frame's (`W`,
// `D`), the one the keyboard focus is in (`focusWindow`; a search match: the one
// holding it).
// Each document has a selection of its own, so moves stay inside it, and the caret is
// drawn in that document, where it sits on the text and scrolls and clips with it. Text
// in open shadow roots is the document's too: Chromium's selection reaches into them and
// `Selection.modify` moves into and out of them (extending stops at their boundary), but
// an end in a shadow root may read as a position next to its host, so the ends are read
// through `ends` (the composed range), and the starting points and ancestor walks follow
// the composed tree. When the focus is in a frame of another site (another renderer)
// `enable` answers `{remote: true}` and the shell runs caret mode through that frame's
// DevTools session (`shell/caret.rs`).
(function () {
    if (window.__ermine_caret) {
        return;
    }

    // The window and document caret mode works in (set by `enable`).
    let W = window;
    let D = document;
    let caret = null;
    let selecting = false;
    let lineMode = false;
    let active = false;
    // Where the caret was when caret mode was last left: a search typed in caret mode
    // clears the page's selection, and coming back starts here.
    let last = null;
    let frame = 0;
    // Settles when enable() has its starting selection; every other call runs after it, so
    // a key or an RPC call right after entering caret mode sees the search match.
    let ready = Promise.resolve();

    // Page chrome a reader skips: navigation, headers, footers, sidebars, menus and
    // controls. Their text often comes first in the document, so starting at the first
    // text in view put the caret in the nav bar.
    const CHROME = "nav, header, footer, aside, menu, [role=navigation], [role=banner], " +
        "[role=contentinfo], [role=menu], [role=menubar], [role=toolbar], [role=tablist], " +
        "button, select, textarea, input, label, script, style, noscript, template";

    function sel() {
        return W.getSelection();
    }

    function isEditable(el) {
        return !!el && (el.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(el.tagName));
    }

    function isFrame(el) {
        return !!el && (el.tagName === "IFRAME" || el.tagName === "FRAME");
    }

    function elementOf(node) {
        return node && (node.nodeType === 1 ? node : node.parentElement ||
            (node.parentNode && node.parentNode.host) || null);
    }

    // The parent in the composed tree: out of a shadow root to its host.
    function up(el) {
        if (el.parentElement) {
            return el.parentElement;
        }
        const root = el.parentNode;
        return root && root.nodeType === 11 && root.host ? root.host : null;
    }

    // `el.closest(selector)` through shadow roots.
    function closest(el, selector) {
        for (let n = el; n;) {
            const hit = n.closest(selector);
            if (hit) {
                return hit;
            }
            const root = n.getRootNode();
            n = root && root.host ? root.host : null;
        }
        return null;
    }

    // --- which document -------------------------------------------------------------

    // A same-origin frame's window (null for a frame of another site).
    function frameWindow(el) {
        try {
            const d = el.contentDocument;
            return d && d.defaultView ? d.defaultView : null;
        } catch (e) {
            return null;
        }
    }

    function deepActive(d) {
        let a = d.activeElement;
        while (a && a.shadowRoot && a.shadowRoot.activeElement) {
            a = a.shadowRoot.activeElement;
        }
        return a;
    }

    // The window the keyboard focus is in, down through focused same-origin frames; with
    // `remote`, the element of the frame of another site the focus went on into.
    function focusWindow() {
        let w = window;
        for (;;) {
            const a = deepActive(w.document);
            if (!isFrame(a)) {
                return {win: w, remote: null};
            }
            const f = frameWindow(a);
            if (!f) {
                return {win: w, remote: a};
            }
            w = f;
        }
    }

    // (A selection inside a shadow root may read as collapsed next to its host; its text
    // tells.)
    function hasSelection(w) {
        try {
            const s = w.getSelection();
            return !!s && s.rangeCount > 0 && (!s.isCollapsed || String(s) !== "");
        } catch (e) {
            return false;
        }
    }

    // This window or a same-origin frame below it holding a selection (depth first).
    function selectionWindow(w) {
        if (hasSelection(w)) {
            return w;
        }
        for (let i = 0; i < w.frames.length; ++i) {
            let f = null;
            try {
                f = w.frames[i].document ? w.frames[i] : null;
            } catch (e) {
                // another site's frame
            }
            const hit = f && selectionWindow(f);
            if (hit) {
                return hit;
            }
        }
        return null;
    }

    // Whether a frame of another site is below `w` (one that `selectionWindow` cannot see).
    function hasRemoteFrames(w) {
        for (let i = 0; i < w.frames.length; ++i) {
            try {
                if (!w.frames[i].document || hasRemoteFrames(w.frames[i])) {
                    return true;
                }
            } catch (e) {
                return true;
            }
        }
        return false;
    }

    function use(w) {
        W = w;
        D = w.document;
    }

    // --- drawing -----------------------------------------------------------------------

    // The caret: a bar in the top layer (a manual popover, above dialogs and any z-index).
    // Placed in document coordinates (`position:absolute` against the initial containing
    // block), so it moves with the page in the same frame when the page scrolls; a
    // `fixed` bar was redrawn a frame later and trailed the text. Orange with a white and
    // a black ring, so it shows on light and dark pages alike.
    function ensureCaret() {
        if (caret && caret.isConnected && caret.ownerDocument === D) {
            return caret;
        }
        if (caret) {
            caret.remove();
        }
        caret = D.createElement("div");
        caret.id = "ermine-caret";
        caret.style.cssText =
            "position:absolute;inset:auto;width:2px;height:16px;margin:0;padding:0;border:0;" +
            "overflow:visible;background:#ff6a00;border-radius:1px;pointer-events:none;" +
            "box-shadow:0 0 0 1px #fff,0 0 0 2px #000;z-index:2147483647;display:block;";
        (D.body || D.documentElement).appendChild(caret);
        if (typeof caret.showPopover === "function") {
            caret.setAttribute("popover", "manual");
            try {
                caret.showPopover();
            } catch (e) {
                // Not shown as a popover: the z-index applies.
            }
        }
        return caret;
    }

    function focusRect() {
        const s = sel();
        if (!s || s.rangeCount === 0 || !s.focusNode) {
            return null;
        }
        const f = ends(s).focus;
        const r = D.createRange();
        try {
            r.setStart(f.node, f.offset);
            r.setEnd(f.node, f.offset);
        } catch (e) {
            return null;
        }
        let rect = r.getBoundingClientRect();
        if (rect.height === 0) {
            const rects = r.getClientRects();
            if (rects.length > 0) {
                rect = rects[0];
            }
        }
        if (rect.height === 0) {
            const el = elementOf(f.node);
            if (el) {
                rect = el.getBoundingClientRect();
            }
        }
        return rect;
    }

    function inView(rect) {
        return !!rect && (rect.width > 0 || rect.height > 0) && rect.bottom > 0 &&
            rect.top < W.innerHeight && rect.right > 0 && rect.left < W.innerWidth;
    }

    // How far a box scrolls to keep the caret at least `margin` px inside [lo, hi): by the
    // least amount, as an editor's scrolloff does, so a held `j` scrolls line by line; a
    // caret more than half a view outside (`G`, a paragraph jump) is centred instead.
    function scrollDelta(top, bottom, lo, hi, margin) {
        const size = hi - lo;
        margin = Math.min(margin, size / 4);
        if (top < lo - size / 2 || bottom > hi + size / 2) {
            return (top + bottom) / 2 - (lo + hi) / 2;
        }
        if (top < lo + margin) {
            return top - (lo + margin);
        }
        if (bottom > hi - margin) {
            return bottom - (hi - margin);
        }
        return 0;
    }

    // Scroll without the page's `scroll-behavior: smooth`: an animated scroll left the
    // caret's rect stale for the next key and lagged behind held keys.
    function scrollNow(target, dx, dy) {
        if (dx || dy) {
            target.scrollBy({left: dx, top: dy, behavior: "instant"});
        }
    }

    // Bring the caret into view, with a margin of three of its lines: inside every
    // scrolling box around it (through shadow roots), then the document.
    function reveal() {
        const s = sel();
        if (!s || s.rangeCount === 0) {
            return;
        }
        let r = focusRect();
        if (!r) {
            return;
        }
        const margin = 3 * Math.max(r.height, 14);
        const root = D.scrollingElement || D.documentElement;
        for (let n = elementOf(ends(s).focus.node); n && n !== root && n !== D.body;
            n = up(n)) {
            if (n.scrollHeight <= n.clientHeight && n.scrollWidth <= n.clientWidth) {
                continue;
            }
            const st = W.getComputedStyle(n);
            if (!/(auto|scroll|overlay)/.test(st.overflowY + " " + st.overflowX)) {
                continue;
            }
            const b = n.getBoundingClientRect();
            const top = b.top + n.clientTop;
            const left = b.left + n.clientLeft;
            scrollNow(n, scrollDelta(r.left, r.right, left, left + n.clientWidth, 8),
                scrollDelta(r.top, r.bottom, top, top + n.clientHeight, margin));
            r = focusRect();
            if (!r) {
                return;
            }
        }
        scrollNow(W, scrollDelta(r.left, r.right, 0, W.innerWidth, 8),
            scrollDelta(r.top, r.bottom, 0, W.innerHeight, margin));
    }

    // Draw the caret at the selection's focus.
    function draw() {
        if (!active) {
            return;
        }
        const rect = focusRect();
        const c = ensureCaret();
        if (!rect || (rect.height === 0 && rect.width === 0)) {
            c.style.display = "none";
            return;
        }
        c.style.display = "block";
        c.style.left = (rect.left + W.scrollX - 1) + "px";
        c.style.top = (rect.top + W.scrollY) + "px";
        c.style.height = Math.max(rect.height, 14) + "px";
    }

    // After a move: keep the caret in view, as a text editor would, and draw it. In a
    // frame, the pages around it scroll the frame's caret into view too (Chromium carries
    // `scrollIntoView` across frames, also of other sites; "nearest" leaves a caret in
    // view where it is).
    function updateCaret() {
        if (!active) {
            return;
        }
        reveal();
        draw();
        if (W !== W.top && caret && caret.style.display !== "none") {
            caret.scrollIntoView({block: "nearest", inline: "nearest", behavior: "instant"});
        }
    }

    function onScroll() {
        if (!frame) {
            frame = W.requestAnimationFrame(function () {
                frame = 0;
                draw();
            });
        }
    }

    // --- starting points -----------------------------------------------------------------

    // The first text node under `root` that `accept` takes, in tree order, an open shadow
    // root before its host's children.
    function findText(root, accept) {
        const walker = D.createTreeWalker(root, NodeFilter.SHOW_ELEMENT | NodeFilter.SHOW_TEXT);
        for (let n = walker.nextNode(); n; n = walker.nextNode()) {
            if (n.nodeType === 3) {
                const v = accept(n);
                if (v === NodeFilter.FILTER_ACCEPT) {
                    return n;
                }
                continue;
            }
            if (n.shadowRoot) {
                const hit = findText(n.shadowRoot, accept);
                if (hit) {
                    return hit;
                }
            }
        }
        return null;
    }

    // The first non-blank, rendered text in `el`: {node, offset} at its first letter.
    function firstText(el) {
        const node = findText(el, function (node) {
            const p = node.parentElement;
            if (!node.nodeValue.trim() || !p || p.closest("script, style, noscript")) {
                return NodeFilter.FILTER_REJECT;
            }
            return p.getClientRects().length > 0
                ? NodeFilter.FILTER_ACCEPT : NodeFilter.FILTER_REJECT;
        });
        return node ? {node: node, offset: node.nodeValue.search(/\S/)} : null;
    }

    // Text a reader reads: not in the page chrome, not in a bar pinned to the viewport.
    function readable(el) {
        if (!el || closest(el, CHROME) || isEditable(el)) {
            return false;
        }
        for (let n = el; n && n !== D.body && n !== D.documentElement; n = up(n)) {
            const pos = W.getComputedStyle(n).position;
            if (pos === "fixed" || pos === "sticky") {
                return false;
            }
        }
        return true;
    }

    // The text position at a point (what a click there would give), in a shadow root too:
    // `caretRangeFromPoint` stops at the host, `caretPositionFromPoint` goes into the
    // shadow roots it is given, the ones `elementFromPoint` finds on the way down.
    function textAt(x, y) {
        const roots = [];
        let el = D.elementFromPoint(x, y);
        while (el && el.shadowRoot && roots.indexOf(el.shadowRoot) < 0) {
            roots.push(el.shadowRoot);
            el = el.shadowRoot.elementFromPoint(x, y);
        }
        if (roots.length && typeof D.caretPositionFromPoint === "function") {
            const p = D.caretPositionFromPoint(x, y, {shadowRoots: roots});
            return p ? {node: p.offsetNode, offset: p.offset} : null;
        }
        const r = D.caretRangeFromPoint(x, y);
        return r ? {node: r.startContainer, offset: r.startOffset} : null;
    }

    // The start of the first line of readable text from the viewport's top left: probe
    // down the left half of the viewport for a text position, skipping the page chrome,
    // then go to the start of that line.
    function readableLine() {
        if (typeof D.caretRangeFromPoint !== "function") {
            return null;
        }
        const w = W.innerWidth;
        const h = W.innerHeight;
        for (let y = 4; y < h; y += 12) {
            for (const fx of [0.08, 0.2, 0.35, 0.5]) {
                const p = textAt(w * fx, y);
                const node = p && p.node;
                if (!node || node.nodeType !== 3 || !node.nodeValue.trim()) {
                    continue;
                }
                if (!readable(node.parentElement)) {
                    continue;
                }
                return {node: node, offset: p.offset, line: true};
            }
        }
        return null;
    }

    // The first visible text in the viewport (the rule before 1.6), else the document start.
    function firstVisibleText() {
        const node = findText(D.body || D.documentElement, function (node) {
            if (!node.nodeValue.trim()) {
                return NodeFilter.FILTER_REJECT;
            }
            const el = node.parentElement;
            if (!el || el.closest("script, style, noscript, #ermine-caret")) {
                return NodeFilter.FILTER_REJECT;
            }
            const style = W.getComputedStyle(el);
            if (style.visibility === "hidden" || style.display === "none") {
                return NodeFilter.FILTER_REJECT;
            }
            const r = el.getBoundingClientRect();
            if (r.bottom < 0 || r.top > W.innerHeight || r.width === 0) {
                return NodeFilter.FILTER_SKIP;
            }
            return NodeFilter.FILTER_ACCEPT;
        });
        if (node) {
            return {node: node, offset: node.nodeValue.search(/\S/)};
        }
        return {node: D.body || D.documentElement, offset: 0};
    }

    function rectAt(p) {
        try {
            const r = D.createRange();
            r.setStart(p.node, p.offset);
            r.setEnd(p.node, p.offset);
            const rect = r.getBoundingClientRect();
            return rect.height > 0 ? rect : elementOf(p.node).getBoundingClientRect();
        } catch (e) {
            return null;
        }
    }

    function state() {
        return selecting ? (lineMode ? "lines" : "chars") : "off";
    }

    // The open shadow roots in and under `host`'s.
    function shadowRootsOf(host) {
        const roots = [host.shadowRoot];
        for (let i = 0; i < roots.length; ++i) {
            const w = D.createTreeWalker(roots[i], NodeFilter.SHOW_ELEMENT);
            for (let n = w.nextNode(); n; n = w.nextNode()) {
                if (n.shadowRoot) {
                    roots.push(n.shadowRoot);
                }
            }
        }
        return roots;
    }

    // The shadow hosts next to a position: a selection end in a shadow root reads as a
    // position next to its host (`focusNode` the host's parent, the offset its index).
    function hostsAt(node, offset, out) {
        if (node && node.nodeType === 1) {
            for (const c of [node.childNodes[offset], node.childNodes[offset - 1]]) {
                if (c && c.shadowRoot && out.indexOf(c) < 0) {
                    out.push(c);
                }
            }
        }
        return out;
    }

    // The selection's anchor and focus as {node, offset}. Chromium reports an end in a
    // shadow root as itself when the API put it there, but next to its host once the mouse
    // or `Selection.modify` did: then the composed range, given the hosts' shadow roots,
    // has the text node (`direction` says which end is the focus).
    function ends(s) {
        const anchor = {node: s.anchorNode, offset: s.anchorOffset};
        const focus = {node: s.focusNode, offset: s.focusOffset};
        const hosts = hostsAt(focus.node, focus.offset, hostsAt(anchor.node, anchor.offset, []));
        if (hosts.length === 0 || typeof s.getComposedRanges !== "function") {
            return {anchor: anchor, focus: focus};
        }
        const r = s.getComposedRanges({shadowRoots: [].concat(...hosts.map(shadowRootsOf))})[0];
        if (!r) {
            return {anchor: anchor, focus: focus};
        }
        const first = {node: r.startContainer, offset: r.startOffset};
        const second = {node: r.endContainer, offset: r.endOffset};
        return s.direction === "backward" ? {anchor: second, focus: first}
            : {anchor: first, focus: second};
    }

    // Collapse the selection at its focus.
    function collapseToFocus(s) {
        const f = ends(s).focus;
        s.collapse(f.node, f.offset);
    }

    // Set a selection that reads as next to a shadow host through the API, so the checks
    // in `start` see its text nodes.
    function unshadow(s) {
        if (s.rangeCount === 0) {
            return;
        }
        const e = ends(s);
        if (e.anchor.node === s.anchorNode && e.focus.node === s.focusNode) {
            return;
        }
        try {
            s.setBaseAndExtent(e.anchor.node, e.anchor.offset, e.focus.node, e.focus.offset);
        } catch (err) {
            // left as it was
        }
    }

    // Where caret mode starts, in this order:
    // 1. a selection made with the mouse: kept, and caret mode starts selecting from it;
    //    a caret a click left in view (or where caret mode was left, if still in view);
    // 2. (the search match: `enable(true)`, handled there);
    // 3. the focused element's text (a link reached with Tab, an element a hint focused),
    //    when it is in view and not a text field;
    // 4. the start of the first line of readable text in view (`readableLine`);
    // 5. the first visible text, else the document start.
    function start() {
        const s = sel();
        unshadow(s);
        if (s.rangeCount > 0 && !s.isCollapsed) {
            selecting = true;
            return;
        }
        if (s.rangeCount > 0 && s.isCollapsed && s.focusNode &&
                s.focusNode !== D.body && inView(rectAt({node: s.focusNode,
                    offset: s.focusOffset}))) {
            return;
        }
        let p = null;
        if (last && last.node.isConnected && last.node.ownerDocument === D &&
                inView(rectAt(last))) {
            p = last;
        }
        const focused = deepActive(D);
        if (!p && focused && focused !== D.body && focused !== D.documentElement &&
                !isEditable(focused) && !isFrame(focused) &&
                inView(focused.getBoundingClientRect())) {
            p = firstText(focused);
        }
        p = p || readableLine() || firstVisibleText();
        try {
            s.collapse(p.node, p.offset);
            if (p.line) {
                s.modify("move", "backward", "lineboundary");
            }
        } catch (e) {
            // nothing selectable
        }
    }

    // The element hint `id` names (`hint text caret`), in this page or a same-origin frame.
    function hinted(id) {
        const el = window.__ermine_hints && window.__ermine_hints.element(id);
        return el && el.isConnected ? el : null;
    }

    // The caret goes to the start of the hinted element's text.
    function startAt(el) {
        const p = firstText(el) || {node: el, offset: 0};
        try {
            sel().collapse(p.node, p.offset);
        } catch (e) {
            start();
        }
    }

    // A link Chromium focused because the search match was in it: the focus (and its
    // ring) would stay after caret mode.
    function dropFindFocus() {
        const s = sel();
        const a = D.activeElement;
        if (a && a !== D.body && !isEditable(a) && s.anchorNode &&
                a.contains(s.anchorNode)) {
            a.blur();
        }
    }

    function activate() {
        active = true;
        selecting = false;
        lineMode = false;
        D.addEventListener("scroll", onScroll, {capture: true, passive: true});
        W.addEventListener("resize", onScroll, {passive: true});
    }

    // The answer that sends caret mode on into a cross-site frame: the one the focus is
    // in (`focused`, `remoteFrame` names it), else the one holding the search match, which
    // the shell asks the frames for.
    function remote(focused) {
        return {remote: true, focused: focused};
    }

    // from: false (the page decides, `start`, in the document the keyboard focus is in, a
    // click on a frame's text focuses that frame); "here" (the same, but in this document
    // when the focus is in a frame of another site, which the shell could not reach); true: the shell just stopped a find keeping its active match as
    // the selection (CEF's stop_finding(0)), start selecting from it; that selection may
    // land after this call, so wait for it briefly; {hint: id}: at that hint's text.
    // Answers the selection state (a Promise when waiting), or {remote: true} when the
    // focus (or the search match) is in a frame of another site (`remote`).
    function enable(from) {
        if (from && typeof from === "object") {
            const el = hinted(from.hint);
            use(el ? el.ownerDocument.defaultView : window);
            activate();
            if (el) {
                startAt(el);
            } else {
                start();
            }
            updateCaret();
            return state();
        }
        if (from !== true) {
            const f = focusWindow();
            if (f.remote && from !== "here") {
                return remote(true);
            }
            use(f.win);
            activate();
            start();
            updateCaret();
            return state();
        }
        use(window);
        active = true;
        ready = new Promise(function (resolve) {
            let tries = 0;
            (function wait() {
                const w = active && selectionWindow(window);
                if (w) {
                    use(w);
                    activate();
                    selecting = true;
                    dropFindFocus();
                    updateCaret();
                    resolve(state());
                } else if (!active || ++tries > 20 || (tries > 4 && focusWindow().remote)) {
                    const f = focusWindow();
                    if (!active) {
                        resolve(state());
                    } else if (f.remote || hasRemoteFrames(window)) {
                        // The match is in a frame this document cannot see into (the
                        // find focuses the frame holding it: no need to wait it out).
                        active = false;
                        resolve(remote(!!f.remote));
                    } else {
                        use(f.win);
                        activate();
                        start();
                        updateCaret();
                        resolve(state());
                    }
                } else {
                    setTimeout(wait, 15);
                }
            })();
        });
        return ready;
    }

    function disable() {
        active = false;
        selecting = false;
        lineMode = false;
        D.removeEventListener("scroll", onScroll, {capture: true});
        W.removeEventListener("resize", onScroll);
        if (caret) {
            caret.remove();
            caret = null;
        }
        // Collapse rather than clear: nothing stays selected, and a find (`n` after
        // `/word` `v` `y`) goes on from where the caret was instead of the top.
        const s = sel();
        if (s && s.rangeCount > 0 && s.focusNode) {
            last = ends(s).focus;
            s.collapse(last.node, last.offset);
        }
        return true;
    }

    function alter() {
        return selecting ? "extend" : "move";
    }

    // The selection a move starts from. In a new document under caret mode (the page
    // navigated, this script came back with the key) caret mode starts again where the
    // focus is, as `enable` would.
    function current() {
        if (!active) {
            use(focusWindow().win);
            activate();
        }
        const s = sel();
        if (s.rangeCount === 0) {
            start();
        }
        return s;
    }

    // direction: forward|backward; granularity per Selection.modify.
    function move(direction, granularity, count) {
        const s = current();
        for (let i = 0; i < (count || 1); ++i) {
            s.modify(alter(), direction, granularity);
        }
        if (lineMode) {
            extendToLines();
        }
        updateCaret();
        return true;
    }

    function toBoundary(where) {
        const s = current();
        if (where === "start") {
            s.modify(alter(), "backward", "documentboundary");
        } else {
            s.modify(alter(), "forward", "documentboundary");
        }
        updateCaret();
        return true;
    }

    // Whether the anchor comes first. `direction` also answers across shadow boundaries,
    // where compareDocumentPosition says only "disconnected".
    function anchorFirst(s, e) {
        if (e.anchor.node === e.focus.node) {
            return e.anchor.offset <= e.focus.offset;
        }
        if (s.direction === "forward" || s.direction === "backward") {
            return s.direction === "forward";
        }
        return (e.anchor.node.compareDocumentPosition(e.focus.node) &
            Node.DOCUMENT_POSITION_FOLLOWING) !== 0;
    }

    // Line selection: the selection always covers whole lines.
    function extendToLines() {
        const s = sel();
        if (s.rangeCount === 0) {
            return;
        }
        const e = ends(s);
        const first = anchorFirst(s, e);
        // Move the anchor to its line boundary, then the focus to the other one.
        s.collapse(e.anchor.node, e.anchor.offset);
        s.modify("move", first ? "backward" : "forward", "lineboundary");
        const a = ends(s).focus;
        s.collapse(e.focus.node, e.focus.offset);
        s.modify("move", first ? "forward" : "backward", "lineboundary");
        const f = ends(s).focus;
        s.setBaseAndExtent(a.node, a.offset, f.node, f.offset);
    }

    // `onlyOn` (`selection-toggle --on`, the Shift-arrows): start selecting, never stop.
    function toggleSelection(line, onlyOn) {
        const s = sel();
        if (selecting && onlyOn) {
            return state();
        }
        if (selecting && (!!line === lineMode)) {
            // Turning selection off keeps the caret at the focus.
            selecting = false;
            lineMode = false;
            if (s.rangeCount > 0) {
                collapseToFocus(s);
            }
        } else {
            selecting = true;
            lineMode = !!line;
            if (lineMode) {
                extendToLines();
            }
        }
        updateCaret();
        return state();
    }

    function dropSelection() {
        const s = sel();
        if (s.rangeCount > 0) {
            collapseToFocus(s);
        }
        selecting = false;
        lineMode = false;
        updateCaret();
        return state();
    }

    function reverseSelection() {
        const s = sel();
        if (s.rangeCount === 0 || s.isCollapsed) {
            return false;
        }
        const e = ends(s);
        s.setBaseAndExtent(e.focus.node, e.focus.offset, e.anchor.node, e.anchor.offset);
        updateCaret();
        return true;
    }

    // The selected text: caret mode's document's; outside caret mode (`yank selection` in
    // normal mode) the one of the document the focus is in, or `remote` when that is a
    // frame of another site.
    function selectedText() {
        if (!active) {
            const f = focusWindow();
            return f.remote ? remote(true) : String(f.win.getSelection());
        }
        return String(sel());
    }

    // The link under the selection focus (or containing the selection), else null.
    function selectedLink() {
        const s = sel();
        if (s.rangeCount === 0) {
            return null;
        }
        const node = elementOf(ends(s).focus.node);
        let a = node ? closest(node, "a[href]") : null;
        if (!a && !s.isCollapsed) {
            const range = s.getRangeAt(0);
            const common = range.commonAncestorContainer;
            const root = common.nodeType === 1 ? common : common.parentElement;
            if (root) {
                for (const link of root.querySelectorAll("a[href]")) {
                    if (range.intersectsNode(link)) {
                        a = link;
                        break;
                    }
                }
            }
        }
        return a ? a.href : null;
    }

    // The caret's position in this page's viewport (tests and RPC scripts read it): a
    // caret in a same-origin frame is offset by the frames' content boxes. In a frame of
    // another site (its own session) the rect is that frame's.
    function caretRect() {
        if (!caret || !caret.isConnected || caret.style.display === "none") {
            return null;
        }
        const r = caret.getBoundingClientRect();
        let x = r.left;
        let y = r.top;
        for (let w = W; w !== window && w.frameElement; w = w.parent) {
            const f = w.frameElement;
            const b = f.getBoundingClientRect();
            const st = w.parent.getComputedStyle(f);
            x += b.left + f.clientLeft + parseFloat(st.paddingLeft);
            y += b.top + f.clientTop + parseFloat(st.paddingTop);
        }
        return {x: x, y: y, width: r.width, height: r.height};
    }

    // The element of the cross-site frame the focus is in (null: none): the shell asks
    // DevTools for its frame id (`DOM.describeNode`), which names that frame's session.
    function remoteFrame() {
        return focusWindow().remote;
    }

    // The calls the shell makes, each after enable() has settled (they answer Promises).
    function after(fn) {
        return function () {
            const args = arguments;
            return ready.then(function () {
                return fn.apply(null, args);
            });
        };
    }

    window.__ermine_caret = {
        enable: enable,
        disable: disable,
        move: after(move),
        toBoundary: after(toBoundary),
        toggleSelection: after(toggleSelection),
        dropSelection: after(dropSelection),
        reverseSelection: after(reverseSelection),
        selectedText: after(selectedText),
        selectedLink: after(selectedLink),
        state: state,
        caretRect: caretRect,
        remoteFrame: remoteFrame,
    };
})();
