// Ermine hints, page side. Port of the parts of qutebrowser's webelem.js that hints need
// (visibility test, same-origin frame walk, element serialization) plus the label layer:
// labels are drawn in the page because the web view covers the chrome. The shell decides
// which labels exist and when one fires; this file only finds elements, draws and acts.
//
// Beyond qutebrowser: discovery walks open shadow roots, adds `cursor: pointer` elements
// for the `all` group, drops what a modal dialog, `inert` or a modal's `aria-hidden` makes
// unclickable; the labels live in the top layer (a manual popover) so `<dialog>` and popover
// menus do not cover them; `prepare` re-measures an element at click time and checks that
// it is the topmost element at the click point; `focusInput` picks the input of the
// topmost overlay.
//
// Installed under `window.__ermine_hints`; every call from the shell is prefixed with this
// file, so the guard below makes the install idempotent.
(function () {
    if (window.__ermine_hints) {
        return;
    }

    // id -> {elem, rect (viewport CSS px, frame offset applied)}
    let elements = [];
    let container = null;

    const EDITABLE_INPUT_TYPES = [
        "text", "email", "url", "tel", "number", "password", "search", "date", "time",
        "datetime", "datetime-local", "month", "week",
    ];

    function tagName(elem) {
        if (typeof elem.tagName === "string") {
            return elem.tagName.toLowerCase();
        }
        if (typeof elem.nodeName === "string") {
            return elem.nodeName.toLowerCase();
        }
        return "";
    }

    function isWritable(elem) {
        return !elem.disabled && !elem.readOnly;
    }

    // qutebrowser's `is_editable(strict=True)`: what gets focus + insert mode instead of a
    // click. A `role=combobox` that is not itself a text field (Select2's <span>, ARIA 1.2's
    // select-only combobox) is a button that opens a list, so it is clicked.
    function isEditable(elem) {
        const tag = tagName(elem);
        if (elem.isContentEditable && isWritable(elem)) {
            return true;
        }
        const role = elem.getAttribute ? elem.getAttribute("role") : null;
        if (role === "textbox" && isWritable(elem)) {
            return true;
        }
        if (tag === "input") {
            const type = (elem.getAttribute("type") || "text").toLowerCase();
            return EDITABLE_INPUT_TYPES.includes(type) && isWritable(elem);
        }
        if (tag === "textarea") {
            return isWritable(elem);
        }
        return false;
    }

    // The parent across shadow boundaries (a shadow root's host).
    function composedParent(node) {
        if (node.parentElement) {
            return node.parentElement;
        }
        const root = node.getRootNode ? node.getRootNode() : null;
        return root && root.host ? root.host : null;
    }

    // Whether `outer` contains `inner`, across shadow roots and same-origin frames.
    function composedContains(outer, inner) {
        let n = inner;
        while (n) {
            if (n === outer) {
                return true;
            }
            let p = composedParent(n);
            if (!p && n.ownerDocument && n.ownerDocument.defaultView) {
                try {
                    p = n.ownerDocument.defaultView.frameElement;
                } catch (e) {
                    p = null;
                }
            }
            n = p;
        }
        return false;
    }

    function inViewport(rect, width, height) {
        return !(rect.top > height || rect.bottom < 0 || rect.left > width || rect.right < 0);
    }

    // Adopted from vimperator via qutebrowser: on screen, has a client rect, not hidden by CSS.
    function isVisible(elem, win, offset) {
        const bounding = elem.getBoundingClientRect();
        if (!bounding) {
            return false;
        }
        const shifted = {
            top: bounding.top + offset.y,
            bottom: bounding.bottom + offset.y,
            left: bounding.left + offset.x,
            right: bounding.right + offset.x,
        };
        if (!inViewport(shifted, window.innerWidth, window.innerHeight)) {
            return false;
        }
        if (win !== window && !inViewport(bounding, win.innerWidth, win.innerHeight)) {
            return false;
        }
        const rects = elem.getClientRects();
        if (!rects || rects.length === 0) {
            return false;
        }
        if (bounding.width === 0 && bounding.height === 0 && tagName(elem) !== "area") {
            return false;
        }
        const style = win.getComputedStyle(elem, null);
        if (style.getPropertyValue("visibility") !== "visible" ||
                style.getPropertyValue("display") === "none" ||
                style.getPropertyValue("opacity") === "0") {
            // visibility and display are inherited, opacity is not; an <area> is visible when
            // the <img> using its map is.
            if (tagName(elem) !== "area") {
                return false;
            }
            const map = elem.parentNode;
            const name = map && map.name;
            if (!name) {
                return false;
            }
            const doc = elem.ownerDocument;
            const img = doc.querySelector("img[usemap='#" + CSS.escape(name) + "']");
            if (!img || !isVisible(img, win, offset)) {
                return false;
            }
        }
        return true;
    }

    // The first client rect with a usable size (qutebrowser's `rect_on_view`), else the
    // bounding rect; in top-window viewport coordinates.
    function elemRect(elem, offset) {
        const rects = elem.getClientRects();
        let rect = null;
        for (let i = 0; i < rects.length; ++i) {
            if (rects[i].width > 1 && rects[i].height > 1) {
                rect = rects[i];
                break;
            }
        }
        if (!rect) {
            rect = elem.getBoundingClientRect();
        }
        return {
            x: rect.left + offset.x,
            y: rect.top + offset.y,
            width: rect.width,
            height: rect.height,
        };
    }

    // Offset of a (same-origin) frame's viewport in the top window's viewport.
    function frameOffset(win) {
        let x = 0;
        let y = 0;
        let w = win;
        try {
            while (w && w !== window && w.frameElement) {
                const fe = w.frameElement;
                const r = fe.getBoundingClientRect();
                x += r.left + fe.clientLeft;
                y += r.top + fe.clientTop;
                w = fe.ownerDocument.defaultView;
            }
        } catch (e) {
            // Cross-origin parent: cannot happen for frames we found ourselves.
        }
        return {x: x, y: y};
    }

    function resolvedUrl(elem, doc) {
        // HTMLAnchorElement/HTMLAreaElement/HTMLLinkElement .href and media .src are already
        // absolute (resolved against <base href> and the element's own document); SVG <a>
        // has an SVGAnimatedString.
        if (typeof elem.href === "string" && elem.href) {
            return elem.href;
        }
        if (elem.href && typeof elem.href.baseVal === "string" && elem.href.baseVal) {
            try {
                return new URL(elem.href.baseVal, doc.baseURI).href;
            } catch (e) {
                return null;
            }
        }
        if (typeof elem.src === "string" && elem.src) {
            return elem.src;
        }
        if (typeof elem.currentSrc === "string" && elem.currentSrc) {
            return elem.currentSrc;
        }
        return null;
    }

    const ATTRS = ["href", "src", "alt", "name", "title", "placeholder", "type", "target", "role"];

    function serialize(elem, offset, doc) {
        const id = elements.length;
        const rect = elemRect(elem, offset);
        elements.push({elem: elem, rect: rect});
        const attrs = {};
        if (elem.getAttribute) {
            for (const a of ATTRS) {
                const v = elem.getAttribute(a);
                if (v !== null && v !== undefined) {
                    attrs[a] = v;
                }
            }
        }
        let text = "";
        if (typeof elem.textContent === "string") {
            text = elem.textContent;
        } else if (typeof elem.text === "string") {
            text = elem.text;
        }
        if (!text.trim() && typeof elem.value === "string") {
            text = elem.value;
        }
        if (!text.trim() && elem.getAttribute) {
            text = elem.getAttribute("aria-label") || elem.getAttribute("title") || "";
        }
        text = text.replace(/\s+/g, " ").trim().slice(0, 200);
        const tag = tagName(elem);
        return {
            id: id,
            tag: tag,
            text: text,
            attrs: attrs,
            url: resolvedUrl(elem, doc),
            rect: rect,
            editable: isEditable(elem),
            link: tag === "a" || tag === "area" || tag === "link" || attrs.role === "link",
        };
    }

    // Every element of a root (document or shadow root), and the open shadow roots and
    // same-origin frames under it, depth first. `visit(root, doc, win, offset, all)` is
    // called once per root with that root's own elements (`all`).
    function walkRoots(visit) {
        const seen = new Set();
        function walk(root, doc, win, offset) {
            if (seen.has(root)) {
                return;
            }
            seen.add(root);
            const all = root.querySelectorAll("*");
            visit(root, doc, win, offset, all);
            for (const el of all) {
                if (el.shadowRoot) {
                    walk(el.shadowRoot, doc, win, offset);
                }
                const tag = tagName(el);
                if (tag === "iframe" || tag === "frame") {
                    try {
                        const fdoc = el.contentDocument;
                        const fwin = el.contentWindow;
                        if (fdoc && fwin && fdoc.documentElement) {
                            walk(fdoc, fdoc, fwin, frameOffset(fwin));
                        }
                    } catch (e) {
                        // Cross-origin frame: not accessible from here.
                    }
                }
            }
        }
        walk(document, document, window, {x: 0, y: 0});
    }

    // Composed ancestor (or self) with the `inert` attribute.
    function isInert(elem) {
        for (let n = elem; n; n = composedParent(n)) {
            if (n.hasAttribute && n.hasAttribute("inert")) {
                return true;
            }
        }
        return false;
    }

    // The open modal dialogs (`showModal()`), in DOM order; the last is taken as topmost.
    function modalDialogs() {
        const out = [];
        walkRoots(function (root, doc, win, offset, all) {
            for (const el of all) {
                if (tagName(el) === "dialog" && el.open) {
                    try {
                        if (el.matches(":modal")) {
                            out.push(el);
                        }
                    } catch (e) {
                        // :modal unsupported: treat as non-modal.
                    }
                }
            }
        });
        return out;
    }

    // MUI, Radix (`hideOthers`) and react-aria hide everything but an open modal or menu
    // from assistive tech with `aria-hidden="true"` on the other children of <body>; those
    // subtrees sit behind the overlay's backdrop and cannot be clicked.
    function hiddenByModal(elem) {
        let n = elem;
        let top = null;
        while (n) {
            const p = composedParent(n);
            if (!p) {
                break;
            }
            if (p === n.ownerDocument.body) {
                top = n;
                break;
            }
            n = p;
        }
        return !!(top && top.getAttribute && top.getAttribute("aria-hidden") === "true");
    }

    function cursorOf(elem, win) {
        try {
            return win.getComputedStyle(elem, null).getPropertyValue("cursor");
        } catch (e) {
            return "";
        }
    }

    // Find elements matching `selector` in the page, its open shadow roots and its
    // same-origin frames. `extra` adds elements whose cursor is a pointer and that have no
    // matched or pointer ancestor (divs with click handlers, as vimium finds them). Returns
    // the serialized list, or {error} for a bad selector. Resets the element table.
    function find(selector, onlyVisible, extra) {
        elements = [];
        try {
            document.createDocumentFragment().querySelector(selector);
        } catch (e) {
            return {error: "Invalid selector: " + e.message};
        }
        const found = [];
        const matched = new Set();
        walkRoots(function (root, doc, win, offset, all) {
            for (const elem of root.querySelectorAll(selector)) {
                matched.add(elem);
                found.push({elem: elem, doc: doc, win: win, offset: offset});
            }
            if (!extra) {
                return;
            }
            const vw = window.innerWidth;
            const vh = window.innerHeight;
            for (const elem of all) {
                if (matched.has(elem) || cursorOf(elem, win) !== "pointer") {
                    continue;
                }
                const parent = composedParent(elem);
                if (parent && cursorOf(parent, win) === "pointer") {
                    continue;
                }
                let covered = false;
                for (let a = parent; a; a = composedParent(a)) {
                    if (matched.has(a)) {
                        covered = true;
                        break;
                    }
                }
                if (covered) {
                    continue;
                }
                // A pointer cursor on half the page is a backdrop or a page-wide wrapper.
                const r = elem.getBoundingClientRect();
                if (r.width * r.height > vw * vh / 2) {
                    continue;
                }
                matched.add(elem);
                found.push({elem: elem, doc: doc, win: win, offset: offset});
            }
        });
        const modals = modalDialogs();
        const modal = modals.length ? modals[modals.length - 1] : null;
        let candidates = found.filter(function (f) {
            if (onlyVisible && !isVisible(f.elem, f.win, f.offset)) {
                return false;
            }
            if (modal && !composedContains(modal, f.elem)) {
                return false;
            }
            return !isInert(f.elem);
        });
        // Only when something is left: a page that keeps aria-hidden on a visible part
        // must not lose all of its hints.
        const shown = candidates.filter(function (f) {
            return !hiddenByModal(f.elem);
        });
        if (shown.length > 0) {
            candidates = shown;
        }
        // Document order across roots is the walk order; keep it.
        return candidates.map(function (f) {
            return serialize(f.elem, f.offset, f.doc);
        });
    }

    function ensureContainer() {
        if (container && container.isConnected) {
            return container;
        }
        container = document.createElement("div");
        container.id = "ermine-hints";
        // Viewport coordinates: the container is fixed, and in the top layer when shown as
        // a popover (above modal dialogs, popovers and any z-index).
        container.style.cssText =
            "position:fixed;inset:0;width:100vw;height:100vh;max-width:none;max-height:none;" +
            "overflow:visible;pointer-events:none;z-index:2147483647;margin:0;padding:0;" +
            "border:0;background:transparent;color:inherit;display:block;";
        if (typeof container.showPopover === "function") {
            container.setAttribute("popover", "manual");
        }
        (document.documentElement || document.body).appendChild(container);
        return container;
    }

    // Put the label layer last in the top layer (again: a dialog opened since is above it).
    function raise() {
        if (!container || typeof container.showPopover !== "function") {
            return;
        }
        try {
            if (container.matches(":popover-open")) {
                container.hidePopover();
            }
            container.showPopover();
        } catch (e) {
            // Not connected or not a popover: the z-index fallback applies.
        }
    }

    function setLabelText(span, text, matched, matchColor) {
        while (span.firstChild) {
            span.removeChild(span.firstChild);
        }
        if (matched > 0) {
            const m = document.createElement("span");
            m.style.color = matchColor;
            m.textContent = text.slice(0, matched);
            span.appendChild(m);
        }
        span.appendChild(document.createTextNode(text.slice(matched)));
    }

    // labels: [{id, text, matched, visible}]; css: label style; matchColor: typed prefix.
    function draw(labels, css, matchColor) {
        stop();
        const c = ensureContainer();
        for (const label of labels) {
            const entry = elements[label.id];
            if (!entry) {
                continue;
            }
            const span = document.createElement("span");
            span.setAttribute("data-ermine-hint", String(label.id));
            span.style.cssText =
                "position:absolute;white-space:nowrap;line-height:normal;box-sizing:border-box;" +
                "left:" + Math.max(0, entry.rect.x) + "px;top:" + Math.max(0, entry.rect.y) +
                "px;" + css;
            setLabelText(span, label.text, label.matched, matchColor);
            if (!label.visible) {
                span.style.display = "none";
            }
            c.appendChild(span);
        }
        raise();
        return labels.length;
    }

    function update(labels, matchColor) {
        if (!container) {
            return 0;
        }
        const byId = {};
        for (const span of container.children) {
            byId[span.getAttribute("data-ermine-hint")] = span;
        }
        let n = 0;
        for (const label of labels) {
            const span = byId[String(label.id)];
            if (!span) {
                continue;
            }
            setLabelText(span, label.text, label.matched, matchColor);
            span.style.display = label.visible ? "" : "none";
            n += 1;
        }
        return n;
    }

    function stop() {
        if (container) {
            container.remove();
            container = null;
        }
        const stale = document.getElementById("ermine-hints");
        if (stale) {
            stale.remove();
        }
    }

    function get(id) {
        const entry = elements[id];
        return entry ? entry.elem : null;
    }

    // The topmost element at a point of the top viewport, through open shadow roots and
    // same-origin frames.
    function deepElementFromPoint(x, y) {
        let doc = document;
        let lx = x;
        let ly = y;
        let el = doc.elementFromPoint(lx, ly);
        for (let depth = 0; el && depth < 32; depth++) {
            if (el.shadowRoot) {
                const inner = el.shadowRoot.elementFromPoint(lx, ly);
                if (inner && inner !== el) {
                    el = inner;
                    continue;
                }
            }
            const tag = tagName(el);
            if (tag === "iframe" || tag === "frame") {
                try {
                    const fdoc = el.contentDocument;
                    if (fdoc) {
                        const r = el.getBoundingClientRect();
                        lx -= r.left + el.clientLeft;
                        ly -= r.top + el.clientTop;
                        doc = fdoc;
                        const inner = doc.elementFromPoint(lx, ly);
                        if (inner) {
                            el = inner;
                            continue;
                        }
                    }
                } catch (e) {
                    // Cross-origin frame: the frame element is the answer.
                }
            }
            break;
        }
        return el;
    }

    // Click time: re-measure the element (menus animate in, pages scroll) and find a point
    // where it is the topmost element. Scrolls it into view when it is off screen.
    // Returns {x, y, hit} in top-viewport CSS px, or null when the element is gone.
    function prepare(id) {
        const elem = get(id);
        if (!elem || !elem.isConnected) {
            return null;
        }
        const win = elem.ownerDocument.defaultView || window;
        let rect = elemRect(elem, frameOffset(win));
        const onScreen = function (r) {
            const cx = r.x + r.width / 2;
            const cy = r.y + r.height / 2;
            return cx >= 0 && cy >= 0 && cx < window.innerWidth && cy < window.innerHeight;
        };
        if (!onScreen(rect)) {
            try {
                elem.scrollIntoView({block: "center", inline: "center"});
            } catch (e) {
                elem.scrollIntoView();
            }
            rect = elemRect(elem, frameOffset(win));
        }
        const points = [
            [rect.x + rect.width / 2, rect.y + rect.height / 2],
            [rect.x + Math.min(4, rect.width / 2), rect.y + rect.height / 2],
            [rect.x + rect.width / 2, rect.y + Math.min(4, rect.height / 2)],
            [rect.x + Math.min(4, rect.width / 2), rect.y + Math.min(4, rect.height / 2)],
        ];
        for (const [x, y] of points) {
            if (x < 0 || y < 0 || x >= window.innerWidth || y >= window.innerHeight) {
                continue;
            }
            const top = deepElementFromPoint(x, y);
            if (top && (top === elem || composedContains(elem, top))) {
                return {x: x, y: y, hit: true};
            }
        }
        return {x: points[0][0], y: points[0][1], hit: false};
    }

    // Actions on a found element.
    function click(id) {
        const elem = get(id);
        if (!elem) {
            return false;
        }
        if (typeof elem.focus === "function") {
            elem.focus();
        }
        elem.click();
        return true;
    }

    // A click event with modifiers from script (no user activation: popups stay blocked,
    // but page handlers that navigate or open their own UI run).
    function clickModified(id, meta, ctrl, shift) {
        const elem = get(id);
        if (!elem) {
            return false;
        }
        const ev = new MouseEvent("click", {
            bubbles: true, cancelable: true, composed: true, view: window,
            metaKey: meta, ctrlKey: ctrl, shiftKey: shift, button: 0,
        });
        elem.dispatchEvent(ev);
        return true;
    }

    function focus(id) {
        return focusElem(get(id));
    }

    function focusElem(elem) {
        if (!elem) {
            return false;
        }
        elem.focus();
        // Put the caret at the end of existing text, as qutebrowser does for inputs.
        try {
            if (typeof elem.selectionStart === "number" && typeof elem.value === "string") {
                elem.selectionStart = elem.selectionEnd = elem.value.length;
            }
        } catch (e) {
            // Not a text input.
        }
        return true;
    }

    function zIndexOf(elem, win) {
        let best = 0;
        for (let n = elem; n; n = composedParent(n)) {
            let z = NaN;
            try {
                const s = win.getComputedStyle(n, null);
                if (s.getPropertyValue("position") !== "static") {
                    z = parseInt(s.getPropertyValue("z-index"), 10);
                }
            } catch (e) {
                z = NaN;
            }
            if (!isNaN(z) && z > best) {
                best = z;
            }
        }
        return best;
    }

    const OVERLAY_ROLES = ["dialog", "alertdialog", "menu", "listbox", "tooltip"];

    // How far up the visual stack an element is, as [layer, z]: layer 3 inside an open
    // modal dialog, 2 inside an open popover or non-modal dialog, 1 inside an overlay (an
    // element an expanded control points at, an ARIA dialog/menu/listbox, aria-modal, or a
    // positioned child of <body> with a z-index: a portal), 0 the page itself.
    function layerOf(elem, win, controlled) {
        let layer = 0;
        for (let n = elem; n; n = composedParent(n)) {
            const tag = tagName(n);
            try {
                if (tag === "dialog" && n.open) {
                    layer = Math.max(layer, n.matches(":modal") ? 3 : 2);
                }
                if (n.matches && n.matches(":popover-open")) {
                    layer = Math.max(layer, 2);
                }
            } catch (e) {
                // Old selector support.
            }
            if (n.getAttribute) {
                const role = n.getAttribute("role");
                if ((role && OVERLAY_ROLES.includes(role)) ||
                        n.getAttribute("aria-modal") === "true" || controlled.has(n)) {
                    layer = Math.max(layer, 1);
                }
            }
            const parent = composedParent(n);
            if (parent && parent === n.ownerDocument.body) {
                const s = win.getComputedStyle(n, null);
                const pos = s.getPropertyValue("position");
                if ((pos === "fixed" || pos === "absolute") &&
                        parseInt(s.getPropertyValue("z-index"), 10) > 0) {
                    layer = Math.max(layer, 1);
                }
            }
        }
        return [layer, zIndexOf(elem, win)];
    }

    // `focus-input`: focus the first visible text field of the topmost open dialog,
    // popover, menu or dropdown, else of the page. Returns a short description or null.
    function focusInput() {
        const controlled = new Set();
        const inputs = [];
        walkRoots(function (root, doc, win, offset, all) {
            for (const el of all) {
                if (el.getAttribute && el.getAttribute("aria-expanded") === "true") {
                    for (const attr of ["aria-controls", "aria-owns"]) {
                        for (const ref of (el.getAttribute(attr) || "").split(/\s+/)) {
                            const target = ref && root.getElementById ? root.getElementById(ref) : null;
                            if (target) {
                                controlled.add(target);
                            }
                        }
                    }
                }
                if (isEditable(el)) {
                    inputs.push({elem: el, win: win, offset: offset});
                }
            }
        });
        const modals = modalDialogs();
        const modal = modals.length ? modals[modals.length - 1] : null;
        let best = null;
        let bestKey = null;
        for (const f of inputs) {
            if (!isVisible(f.elem, f.win, f.offset) || isInert(f.elem)) {
                continue;
            }
            if (modal && !composedContains(modal, f.elem)) {
                continue;
            }
            const key = layerOf(f.elem, f.win, controlled);
            // Higher layer wins, then higher z-index; ties keep the first in document order.
            if (!best || key[0] > bestKey[0] || (key[0] === bestKey[0] && key[1] > bestKey[1])) {
                best = f.elem;
                bestKey = key;
            }
        }
        if (!best) {
            return null;
        }
        focusElem(best);
        return tagName(best) + (best.id ? "#" + best.id : "") +
            (best.getAttribute("placeholder") ? " (" + best.getAttribute("placeholder") + ")" : "");
    }

    function removeBlankTarget(id) {
        const elem = get(id);
        if (!elem || !elem.getAttribute) {
            return false;
        }
        if (elem.getAttribute("target") === "_blank") {
            elem.setAttribute("target", "_top");
        }
        return true;
    }

    function remove(id) {
        const elem = get(id);
        if (!elem) {
            return false;
        }
        elem.remove();
        return true;
    }

    // Serialized element, for userscripts (QUTE_SELECTED_HTML).
    function html(id) {
        const elem = get(id);
        return elem ? (elem.outerHTML || "") : "";
    }

    // Current viewport position of an element (re-measured; the page may have scrolled).
    function center(id) {
        const elem = get(id);
        if (!elem) {
            return null;
        }
        const win = elem.ownerDocument.defaultView || window;
        const r = elemRect(elem, frameOffset(win));
        return {x: r.x + r.width / 2, y: r.y + r.height / 2};
    }

    window.__ermine_hints = {
        find: find,
        draw: draw,
        update: update,
        stop: stop,
        click: click,
        clickModified: clickModified,
        prepare: prepare,
        focus: focus,
        focusInput: focusInput,
        removeBlankTarget: removeBlankTarget,
        remove: remove,
        html: html,
        center: center,
    };
})();
