// Ermine caret mode, page side. Built on the DOM Selection API: `Selection.modify` moves
// or extends the selection by character, word, line, paragraph or boundary, and a drawn
// caret follows the focus point (a collapsed selection is invisible). Installed under
// `window.__ermine_caret`; the shell prefixes every call with this file (idempotent guard).
(function () {
    if (window.__ermine_caret) {
        return;
    }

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
        return window.getSelection();
    }

    function isEditable(el) {
        return !!el && (el.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(el.tagName));
    }

    function elementOf(node) {
        return node && (node.nodeType === 1 ? node : node.parentElement);
    }

    // The caret: a bar in the top layer (a manual popover, above dialogs and any z-index).
    // Placed in document coordinates (`position:absolute` against the initial containing
    // block), so it moves with the page in the same frame when the page scrolls; a
    // `fixed` bar was redrawn a frame later and trailed the text. Orange with a white and
    // a black ring, so it shows on light and dark pages alike.
    function ensureCaret() {
        if (caret && caret.isConnected) {
            return caret;
        }
        caret = document.createElement("div");
        caret.id = "ermine-caret";
        caret.style.cssText =
            "position:absolute;inset:auto;width:2px;height:16px;margin:0;padding:0;border:0;" +
            "overflow:visible;background:#ff6a00;border-radius:1px;pointer-events:none;" +
            "box-shadow:0 0 0 1px #fff,0 0 0 2px #000;z-index:2147483647;display:block;";
        (document.body || document.documentElement).appendChild(caret);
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
        const r = document.createRange();
        try {
            r.setStart(s.focusNode, s.focusOffset);
            r.setEnd(s.focusNode, s.focusOffset);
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
            const el = elementOf(s.focusNode);
            if (el) {
                rect = el.getBoundingClientRect();
            }
        }
        return rect;
    }

    function inView(rect) {
        return !!rect && (rect.width > 0 || rect.height > 0) && rect.bottom > 0 &&
            rect.top < window.innerHeight && rect.right > 0 && rect.left < window.innerWidth;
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
    // scrolling box around it, then the page.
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
        const root = document.scrollingElement || document.documentElement;
        for (let n = elementOf(s.focusNode); n && n !== root && n !== document.body;
            n = n.parentElement) {
            if (n.scrollHeight <= n.clientHeight && n.scrollWidth <= n.clientWidth) {
                continue;
            }
            const st = window.getComputedStyle(n);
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
        scrollNow(window, scrollDelta(r.left, r.right, 0, window.innerWidth, 8),
            scrollDelta(r.top, r.bottom, 0, window.innerHeight, margin));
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
        c.style.left = (rect.left + window.scrollX - 1) + "px";
        c.style.top = (rect.top + window.scrollY) + "px";
        c.style.height = Math.max(rect.height, 14) + "px";
    }

    // After a move: keep the caret in view, as a text editor would, and draw it.
    function updateCaret() {
        if (!active) {
            return;
        }
        reveal();
        draw();
    }

    function onScroll() {
        if (!frame) {
            frame = window.requestAnimationFrame(function () {
                frame = 0;
                draw();
            });
        }
    }

    // The first non-blank, rendered text in `el`: {node, offset} at its first letter.
    function firstText(el) {
        const walker = document.createTreeWalker(el, NodeFilter.SHOW_TEXT, {
            acceptNode: function (node) {
                const p = node.parentElement;
                if (!node.nodeValue.trim() || !p || p.closest("script, style, noscript")) {
                    return NodeFilter.FILTER_REJECT;
                }
                return p.getClientRects().length > 0
                    ? NodeFilter.FILTER_ACCEPT : NodeFilter.FILTER_REJECT;
            },
        });
        const node = walker.nextNode();
        return node ? {node: node, offset: node.nodeValue.search(/\S/)} : null;
    }

    // Text a reader reads: not in the page chrome, not in a bar pinned to the viewport.
    function readable(el) {
        if (!el || el.closest(CHROME) || isEditable(el)) {
            return false;
        }
        for (let n = el; n && n !== document.body && n !== document.documentElement;
            n = n.parentElement) {
            const pos = window.getComputedStyle(n).position;
            if (pos === "fixed" || pos === "sticky") {
                return false;
            }
        }
        return true;
    }

    // The start of the first line of readable text from the viewport's top left: probe
    // down the left half of the viewport for a text position (what a click there would
    // give), skipping the page chrome, then go to the start of that line.
    function readableLine() {
        if (typeof document.caretRangeFromPoint !== "function") {
            return null;
        }
        const w = window.innerWidth;
        const h = window.innerHeight;
        for (let y = 4; y < h; y += 12) {
            for (const fx of [0.08, 0.2, 0.35, 0.5]) {
                const r = document.caretRangeFromPoint(w * fx, y);
                const node = r && r.startContainer;
                if (!node || node.nodeType !== 3 || !node.nodeValue.trim()) {
                    continue;
                }
                if (!readable(node.parentElement)) {
                    continue;
                }
                return {node: node, offset: r.startOffset, line: true};
            }
        }
        return null;
    }

    // The first visible text in the viewport (the rule before 1.6), else the document start.
    function firstVisibleText() {
        const walker = document.createTreeWalker(document.body || document.documentElement,
            NodeFilter.SHOW_TEXT, {
                acceptNode: function (node) {
                    if (!node.nodeValue.trim()) {
                        return NodeFilter.FILTER_REJECT;
                    }
                    const el = node.parentElement;
                    if (!el || el.closest("script, style, noscript, #ermine-caret")) {
                        return NodeFilter.FILTER_REJECT;
                    }
                    const style = window.getComputedStyle(el);
                    if (style.visibility === "hidden" || style.display === "none") {
                        return NodeFilter.FILTER_REJECT;
                    }
                    const r = el.getBoundingClientRect();
                    if (r.bottom < 0 || r.top > window.innerHeight || r.width === 0) {
                        return NodeFilter.FILTER_SKIP;
                    }
                    return NodeFilter.FILTER_ACCEPT;
                },
            });
        const node = walker.nextNode();
        if (node) {
            return {node: node, offset: node.nodeValue.search(/\S/)};
        }
        return {node: document.body || document.documentElement, offset: 0};
    }

    function rectAt(p) {
        try {
            const r = document.createRange();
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
        if (s.rangeCount > 0 && !s.isCollapsed) {
            selecting = true;
            return;
        }
        if (s.rangeCount > 0 && s.isCollapsed && s.focusNode &&
                s.focusNode !== document.body && inView(rectAt({node: s.focusNode,
                    offset: s.focusOffset}))) {
            return;
        }
        let p = null;
        if (last && last.node.isConnected && inView(rectAt(last))) {
            p = last;
        }
        const focused = document.activeElement;
        if (!p && focused && focused !== document.body &&
                focused !== document.documentElement && !isEditable(focused) &&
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

    // A hinted element (`hint text caret`): the caret goes to the start of its text.
    function startAtHint(id) {
        const el = window.__ermine_hints && window.__ermine_hints.element(id);
        if (!el || !el.isConnected) {
            start();
            return;
        }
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
        const a = document.activeElement;
        if (a && a !== document.body && !isEditable(a) && s.anchorNode &&
                a.contains(s.anchorNode)) {
            a.blur();
        }
    }

    function activate() {
        active = true;
        selecting = false;
        lineMode = false;
        document.addEventListener("scroll", onScroll, {capture: true, passive: true});
        window.addEventListener("resize", onScroll, {passive: true});
    }

    // from: false (the page decides, `start`); true: the shell just stopped a find keeping
    // its active match as the selection (CEF's stop_finding(0)), start selecting from it;
    // that selection may land after this call, so wait for it briefly; {hint: id}: at
    // that hint's text. Answers the selection state (a Promise when waiting).
    function enable(from) {
        activate();
        if (from && typeof from === "object") {
            startAtHint(from.hint);
            updateCaret();
            return state();
        }
        if (!from) {
            start();
            updateCaret();
            return state();
        }
        ready = new Promise(function (resolve) {
            let tries = 0;
            (function wait() {
                const s = sel();
                if (active && s.rangeCount > 0 && !s.isCollapsed) {
                    selecting = true;
                    dropFindFocus();
                    updateCaret();
                    resolve(state());
                } else if (!active || ++tries > 20) {
                    if (active) {
                        start();
                        updateCaret();
                    }
                    resolve(state());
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
        document.removeEventListener("scroll", onScroll, {capture: true});
        window.removeEventListener("resize", onScroll);
        if (caret) {
            caret.remove();
            caret = null;
        }
        // Collapse rather than clear: nothing stays selected, and a find (`n` after
        // `/word` `v` `y`) goes on from where the caret was instead of the top.
        const s = sel();
        if (s && s.rangeCount > 0 && s.focusNode) {
            last = {node: s.focusNode, offset: s.focusOffset};
            s.collapse(s.focusNode, s.focusOffset);
        }
        return true;
    }

    function alter() {
        return selecting ? "extend" : "move";
    }

    // direction: forward|backward; granularity per Selection.modify.
    function move(direction, granularity, count) {
        const s = sel();
        if (s.rangeCount === 0) {
            enable();
        }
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
        const s = sel();
        if (s.rangeCount === 0) {
            enable();
        }
        if (where === "start") {
            s.modify(alter(), "backward", "documentboundary");
        } else {
            s.modify(alter(), "forward", "documentboundary");
        }
        updateCaret();
        return true;
    }

    // Line selection: the selection always covers whole lines.
    function extendToLines() {
        const s = sel();
        if (s.rangeCount === 0) {
            return;
        }
        const anchorFirst = s.anchorNode === s.focusNode
            ? s.anchorOffset <= s.focusOffset
            : (s.anchorNode.compareDocumentPosition(s.focusNode) & Node.DOCUMENT_POSITION_FOLLOWING) !== 0;
        const anchorNode = s.anchorNode, anchorOffset = s.anchorOffset;
        const focusNode = s.focusNode, focusOffset = s.focusOffset;
        // Move the anchor to its line boundary, then the focus to the other one.
        s.collapse(anchorNode, anchorOffset);
        s.modify("move", anchorFirst ? "backward" : "forward", "lineboundary");
        const a = {node: s.anchorNode, offset: s.anchorOffset};
        s.collapse(focusNode, focusOffset);
        s.modify("move", anchorFirst ? "forward" : "backward", "lineboundary");
        s.setBaseAndExtent(a.node, a.offset, s.focusNode, s.focusOffset);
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
                s.collapse(s.focusNode, s.focusOffset);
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
            s.collapse(s.focusNode, s.focusOffset);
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
        s.setBaseAndExtent(s.focusNode, s.focusOffset, s.anchorNode, s.anchorOffset);
        updateCaret();
        return true;
    }

    function selectedText() {
        return String(sel());
    }

    // The link under the selection focus (or containing the selection), else null.
    function selectedLink() {
        const s = sel();
        if (s.rangeCount === 0) {
            return null;
        }
        let node = s.focusNode;
        if (node && node.nodeType !== 1) {
            node = node.parentElement;
        }
        let a = node ? node.closest("a[href]") : null;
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

    // The caret's position in the viewport (tests and RPC scripts read it).
    function caretRect() {
        if (!caret || !caret.isConnected || caret.style.display === "none") {
            return null;
        }
        const r = caret.getBoundingClientRect();
        return {x: r.left, y: r.top, width: r.width, height: r.height};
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
    };
})();
