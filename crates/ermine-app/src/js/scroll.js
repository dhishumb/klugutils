// Ermine scrolling, page side, for `scroll`, `scroll-px`, `scroll-page` and `scroll-to-perc`.
// qutebrowser scrolls the window; web apps often lock it (`body { overflow: hidden }`, a
// menu's scroll lock) and scroll a <div> instead. The target is, in order:
//   1. the nearest scrollable ancestor of the focused element (a focused menu item scrolls
//      its menu, a clicked message list scrolls the list),
//   2. the window, when the document itself can scroll on that axis,
//   3. the largest visible scrollable element (as vimium does).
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

    function deepActiveElement() {
        let a = document.activeElement;
        while (a && a.shadowRoot && a.shadowRoot.activeElement) {
            a = a.shadowRoot.activeElement;
        }
        return a;
    }

    // Whether `el` scrolls on `axis` ("y" or "x") by itself (overflow auto/scroll/overlay
    // and more content than room).
    function scrolls(el, axis) {
        if (!el || el === document.body || el === document.documentElement) {
            return false;
        }
        const style = getComputedStyle(el);
        const overflow = style.getPropertyValue(axis === "y" ? "overflow-y" : "overflow-x");
        if (overflow !== "auto" && overflow !== "scroll" && overflow !== "overlay") {
            return false;
        }
        return axis === "y" ? el.scrollHeight > el.clientHeight + 1
            : el.scrollWidth > el.clientWidth + 1;
    }

    // Whether the window (the document's scrolling element) scrolls on `axis`.
    function windowScrolls(axis) {
        const se = document.scrollingElement || document.documentElement;
        if (!se) {
            return false;
        }
        const prop = axis === "y" ? "overflow-y" : "overflow-x";
        const html = getComputedStyle(document.documentElement).getPropertyValue(prop);
        const body = document.body ? getComputedStyle(document.body).getPropertyValue(prop) : "";
        // `overflow: hidden` on <html>, or on <body> when it propagates to the viewport
        // (html is `visible`), locks the window.
        if (html === "hidden" || html === "clip" ||
                ((html === "visible" || html === "") && (body === "hidden" || body === "clip"))) {
            return false;
        }
        return axis === "y" ? se.scrollHeight > window.innerHeight + 1
            : se.scrollWidth > window.innerWidth + 1;
    }

    function visibleArea(el) {
        const r = el.getBoundingClientRect();
        const w = Math.min(r.right, window.innerWidth) - Math.max(r.left, 0);
        const h = Math.min(r.bottom, window.innerHeight) - Math.max(r.top, 0);
        return w > 0 && h > 0 ? w * h : 0;
    }

    let lastLargest = null;

    function largest(axis) {
        if (lastLargest && lastLargest.isConnected && scrolls(lastLargest, axis) &&
                visibleArea(lastLargest) > 0) {
            return lastLargest;
        }
        let best = null;
        let bestArea = 0;
        const visit = function (root) {
            for (const el of root.querySelectorAll("*")) {
                if (el.shadowRoot) {
                    visit(el.shadowRoot);
                }
                if (!scrolls(el, axis)) {
                    continue;
                }
                const area = visibleArea(el);
                if (area > bestArea) {
                    best = el;
                    bestArea = area;
                }
            }
        };
        visit(document);
        lastLargest = best;
        return best;
    }

    // The element to scroll on `axis`, or null for the window.
    function target(axis) {
        for (let n = deepActiveElement(); n; n = composedParent(n)) {
            if (scrolls(n, axis)) {
                return n;
            }
        }
        if (windowScrolls(axis)) {
            return null;
        }
        return largest(axis);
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

    function by(dx, dy) {
        if (pdf(dx, dy)) {
            return "pdf";
        }
        const el = target(dy !== 0 ? "y" : "x");
        if (el) {
            el.scrollBy(dx, dy);
        } else {
            window.scrollBy(dx, dy);
        }
        return el ? (el.id || el.tagName.toLowerCase()) : "window";
    }

    // Pages: fx/fy in viewports of the scrolled element.
    function page(fx, fy) {
        if (pdf(window.innerWidth * fx, window.innerHeight * fy)) {
            return "pdf";
        }
        const el = target(fy !== 0 ? "y" : "x");
        const w = el ? el.clientWidth : window.innerWidth;
        const h = el ? el.clientHeight : window.innerHeight;
        if (el) {
            el.scrollBy(w * fx, h * fy);
        } else {
            window.scrollBy(w * fx, h * fy);
        }
        return el ? (el.id || el.tagName.toLowerCase()) : "window";
    }

    // perc: 0..1 of the scrollable range.
    function toPerc(perc, horizontal) {
        // A PDF's length is unknown here: the ends (gg, G) only, by an oversized wheel.
        const end = perc <= 0 ? -1e6 : (perc >= 1 ? 1e6 : 0);
        if (document.contentType === "application/pdf") {
            if (end !== 0) {
                pdf(horizontal ? end : 0, horizontal ? 0 : end);
            }
            return "pdf";
        }
        const axis = horizontal ? "x" : "y";
        const el = target(axis);
        if (el) {
            if (horizontal) {
                el.scrollLeft = (el.scrollWidth - el.clientWidth) * perc;
            } else {
                el.scrollTop = (el.scrollHeight - el.clientHeight) * perc;
            }
        } else {
            const se = document.scrollingElement || document.documentElement;
            if (horizontal) {
                window.scrollTo((se.scrollWidth - window.innerWidth) * perc, window.scrollY);
            } else {
                window.scrollTo(window.scrollX, (se.scrollHeight - window.innerHeight) * perc);
            }
        }
        return el ? (el.id || el.tagName.toLowerCase()) : "window";
    }

    window.__ermine_scroll = {by: by, page: page, toPerc: toPerc};
})();
