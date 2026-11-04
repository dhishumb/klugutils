// Ermine scrolling, page side, for `scroll`, `scroll-px`, `scroll-page` and `scroll-to-perc`.
// qutebrowser scrolls the window; web apps often lock it (`body { overflow: hidden }`, a
// menu's scroll lock) and scroll a <div> instead. The target is, in order:
//   1. the nearest scrollable ancestor of the focused element (a focused menu item scrolls
//      its menu, a clicked message list scrolls the list),
//   2. the window, when the document itself can scroll on that axis,
//   3. the largest visible scrollable element (as vimium does),
// in the document the keyboard focus is in: the page's, or a frame's (`frame-focus`, a
// click into it). A frame with nothing to scroll on that axis passes the scroll on to the
// document around it, as Chromium does with the wheel. A frame of another site runs in a
// renderer of its own: the call answers {remote: tag} without scrolling, and the shell
// sends it on to that frame's DevTools session (`Shell::eval_focused`); there, a frame
// with nothing to scroll answers {none: true} and the shell scrolls the document around
// it (`mode` "outer": the focus is in a frame of another site, scroll around it).
// Installed under `window.__ermine_scroll`; every call is prefixed with this file.
(function () {
    if (window.__ermine_scroll) {
        return;
    }

    function composedParent(node) {
        if (node.parentElement) {
            return node.parentElement;
        }
        const root = node.getRootNode ? node.getRootNode() : null;
        return root && root.host ? root.host : null;
    }

    function deepActiveElement(doc) {
        let a = doc.activeElement;
        while (a && a.shadowRoot && a.shadowRoot.activeElement) {
            a = a.shadowRoot.activeElement;
        }
        return a;
    }

    function isFrame(el) {
        return !!el && (el.tagName === "IFRAME" || el.tagName === "FRAME");
    }

    // The tag `frames.js` names a frame of another site by (the same property).
    const KEY = "__ermineFrameTag";
    const salt = Math.random().toString(36).slice(2, 8);
    let seq = 0;
    function tag(el) {
        if (!el[KEY]) {
            try {
                Object.defineProperty(el, KEY, {value: salt + "." + (++seq)});
            } catch (e) {
                return "";
            }
        }
        return el[KEY];
    }

    // The windows from this one down to the one the keyboard focus is in (same-origin
    // frames), and the element of a frame of another site the focus went on into (null:
    // none).
    function focusChain() {
        const wins = [window];
        for (;;) {
            const a = deepActiveElement(wins[wins.length - 1].document);
            if (!isFrame(a)) {
                return {wins: wins, remote: null};
            }
            let w = null;
            try {
                w = a.contentDocument && a.contentDocument.documentElement ? a.contentWindow : null;
            } catch (e) {
                w = null;
            }
            if (!w) {
                return {wins: wins, remote: a};
            }
            wins.push(w);
        }
    }

    // Whether `el` scrolls on `axis` ("y" or "x") by itself (overflow auto/scroll/overlay
    // and more content than room).
    function scrolls(w, el, axis) {
        const doc = w.document;
        if (!el || el === doc.body || el === doc.documentElement) {
            return false;
        }
        const style = w.getComputedStyle(el);
        const overflow = style.getPropertyValue(axis === "y" ? "overflow-y" : "overflow-x");
        if (overflow !== "auto" && overflow !== "scroll" && overflow !== "overlay") {
            return false;
        }
        return axis === "y" ? el.scrollHeight > el.clientHeight + 1
            : el.scrollWidth > el.clientWidth + 1;
    }

    // Whether the window (the document's scrolling element) scrolls on `axis`.
    function windowScrolls(w, axis) {
        const doc = w.document;
        const se = doc.scrollingElement || doc.documentElement;
        if (!se) {
            return false;
        }
        const prop = axis === "y" ? "overflow-y" : "overflow-x";
        const html = w.getComputedStyle(doc.documentElement).getPropertyValue(prop);
        const body = doc.body ? w.getComputedStyle(doc.body).getPropertyValue(prop) : "";
        // `overflow: hidden` on <html>, or on <body> when it propagates to the viewport
        // (html is `visible`), locks the window.
        if (html === "hidden" || html === "clip" ||
                ((html === "visible" || html === "") && (body === "hidden" || body === "clip"))) {
            return false;
        }
        return axis === "y" ? se.scrollHeight > w.innerHeight + 1
            : se.scrollWidth > w.innerWidth + 1;
    }

    function visibleArea(w, el) {
        const r = el.getBoundingClientRect();
        const width = Math.min(r.right, w.innerWidth) - Math.max(r.left, 0);
        const height = Math.min(r.bottom, w.innerHeight) - Math.max(r.top, 0);
        return width > 0 && height > 0 ? width * height : 0;
    }

    let lastLargest = null;

    function largest(w, axis) {
        if (lastLargest && lastLargest.isConnected && lastLargest.ownerDocument === w.document &&
                scrolls(w, lastLargest, axis) && visibleArea(w, lastLargest) > 0) {
            return lastLargest;
        }
        let best = null;
        let bestArea = 0;
        const visit = function (root) {
            for (const el of root.querySelectorAll("*")) {
                if (el.shadowRoot) {
                    visit(el.shadowRoot);
                }
                if (!scrolls(w, el, axis)) {
                    continue;
                }
                const area = visibleArea(w, el);
                if (area > bestArea) {
                    best = el;
                    bestArea = area;
                }
            }
        };
        visit(w.document);
        lastLargest = best;
        return best;
    }

    // The element to scroll on `axis` in window `w`, or null for the window. `strict`
    // (a frame): undefined when nothing there scrolls on that axis.
    function target(w, axis, strict) {
        for (let n = deepActiveElement(w.document); n; n = composedParent(n)) {
            if (scrolls(w, n, axis)) {
                return n;
            }
        }
        if (windowScrolls(w, axis)) {
            return null;
        }
        const el = largest(w, axis);
        return el || !strict ? el : undefined;
    }

    // Whether this is the page's own document (not a frame of another site reached
    // through its DevTools session, whose parent is out of reach).
    function isTop() {
        try {
            return window.top === window || !!window.parent.document;
        } catch (e) {
            return false;
        }
    }

    // Where to scroll on `axis`: {w, el} (el null: the window), {remote} for a frame of
    // another site the focus is in, {none} when the documents of this renderer around the
    // focus have nothing to scroll and the page around them is another renderer's.
    function pick(axis, mode) {
        const chain = focusChain();
        if (chain.remote && mode !== "outer") {
            return {remote: tag(chain.remote)};
        }
        const top = isTop();
        for (let i = chain.wins.length - 1; i >= 0; i--) {
            const w = chain.wins[i];
            const el = target(w, axis, i > 0 || !top);
            if (el !== undefined) {
                return {w: w, el: el};
            }
        }
        return {none: true};
    }

    function named(t) {
        if (t.remote !== undefined) {
            return {remote: t.remote};
        }
        if (t.none) {
            return {none: true};
        }
        return t.el ? (t.el.id || t.el.tagName.toLowerCase()) : "window";
    }

    // Chromium's PDF viewer scrolls inside its own extension frame, out of this script's
    // reach: ask the browser for a mouse wheel over the middle of the view instead
    // (`__ermine:wheel:x:y:dx:dy`, `Shell::page_signal`). True when the page is a PDF.
    function pdf(dx, dy) {
        if (document.contentType !== "application/pdf") {
            return false;
        }
        console.log("__ermine:wheel:" + Math.round(window.innerWidth / 2) + ":" +
            Math.round(window.innerHeight / 2) + ":" + Math.round(dx) + ":" + Math.round(dy));
        return true;
    }

    function by(dx, dy, mode) {
        if (pdf(dx, dy)) {
            return "pdf";
        }
        const t = pick(dy !== 0 ? "y" : "x", mode);
        if (t.w) {
            (t.el || t.w).scrollBy(dx, dy);
        }
        return named(t);
    }

    // Pages: fx/fy in viewports of the scrolled element.
    function page(fx, fy, mode) {
        if (pdf(window.innerWidth * fx, window.innerHeight * fy)) {
            return "pdf";
        }
        const t = pick(fy !== 0 ? "y" : "x", mode);
        if (t.w) {
            const width = t.el ? t.el.clientWidth : t.w.innerWidth;
            const height = t.el ? t.el.clientHeight : t.w.innerHeight;
            (t.el || t.w).scrollBy(width * fx, height * fy);
        }
        return named(t);
    }

    // perc: 0..1 of the scrollable range.
    function toPerc(perc, horizontal, mode) {
        // A PDF's length is unknown here: the ends (gg, G) only, by an oversized wheel.
        const end = perc <= 0 ? -1e6 : (perc >= 1 ? 1e6 : 0);
        if (document.contentType === "application/pdf") {
            if (end !== 0) {
                pdf(horizontal ? end : 0, horizontal ? 0 : end);
            }
            return "pdf";
        }
        const t = pick(horizontal ? "x" : "y", mode);
        const el = t.el;
        if (el) {
            if (horizontal) {
                el.scrollLeft = (el.scrollWidth - el.clientWidth) * perc;
            } else {
                el.scrollTop = (el.scrollHeight - el.clientHeight) * perc;
            }
        } else if (t.w) {
            const w = t.w;
            const se = w.document.scrollingElement || w.document.documentElement;
            if (horizontal) {
                w.scrollTo((se.scrollWidth - w.innerWidth) * perc, w.scrollY);
            } else {
                w.scrollTo(w.scrollX, (se.scrollHeight - w.innerHeight) * perc);
            }
        }
        return named(t);
    }

    window.__ermine_scroll = {
        by: by,
        page: page,
        toPerc: toPerc,
        // The same around the frame of another site the focus is in.
        outer: {
            by: function (dx, dy) {
                return by(dx, dy, "outer");
            },
            page: function (fx, fy) {
                return page(fx, fy, "outer");
            },
            toPerc: function (perc, horizontal) {
                return toPerc(perc, horizontal, "outer");
            },
        },
    };
})();
