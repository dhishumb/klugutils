// Ermine frames, page side (`__ermine_frames`): the frames of this document, for
// `frame-focus` and for hints in frames of other origins.
//
// A document sees into its same-origin frames but not into a frame of another origin; the
// shell reaches that one's document itself (a frame of another site through its DevTools
// session, `shell/frames.rs`, one of the same site by its frame id) and runs this file
// there too. `list` describes every frame this document can see (same-origin ones nested,
// open shadow roots included) in document order, each with its viewport (its content box)
// and the part of it on screen, in this document's viewport coordinates. A frame of
// another origin is named by a tag kept on its <iframe> element (`tag`): the shell learns
// which document is behind a tag once, from the element `owner` answers
// (`Shell::resolve_tag`), and composes the documents' lists into one map of the page.
//
// Installed under `window.__ermine_frames` in Ermine's world (`shell/world.rs`: the page
// sees neither it nor the tags); every call is prefixed with this file.
(function () {
    if (window.__ermine_frames) {
        return;
    }

    // The tag of a frame element, shared with `scroll.js` and `hints.js` (same property).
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

    // The frame elements of the last `list`, by index.
    let owners = [];

    function isFrame(el) {
        return !!el && (el.tagName === "IFRAME" || el.tagName === "FRAME");
    }

    // A frame's document when this one can reach it (same origin), else null.
    function frameDoc(el) {
        try {
            const d = el.contentDocument;
            return d && d.documentElement ? d : null;
        } catch (e) {
            return null;
        }
    }

    function deepActive(doc) {
        let a = doc.activeElement;
        while (a && a.shadowRoot && a.shadowRoot.activeElement) {
            a = a.shadowRoot.activeElement;
        }
        return a;
    }

    // The frame's viewport in its document's viewport: its content box.
    function contentBox(el, win) {
        const r = el.getBoundingClientRect();
        const s = win.getComputedStyle(el);
        const pl = parseFloat(s.paddingLeft) || 0;
        const pt = parseFloat(s.paddingTop) || 0;
        const pr = parseFloat(s.paddingRight) || 0;
        const pb = parseFloat(s.paddingBottom) || 0;
        return {
            x: r.left + el.clientLeft + pl,
            y: r.top + el.clientTop + pt,
            w: Math.max(0, el.clientWidth - pl - pr),
            h: Math.max(0, el.clientHeight - pt - pb),
        };
    }

    // Rendered and not hidden by CSS (an ancestor's `display: none`, `visibility`, an
    // `opacity: 0`), not behind a modal dialog or inside an `inert` subtree.
    function shown(el, win) {
        if (el.getClientRects().length === 0) {
            return false;
        }
        if (typeof el.checkVisibility === "function") {
            if (!el.checkVisibility({opacityProperty: true, visibilityProperty: true})) {
                return false;
            }
        } else if (win.getComputedStyle(el).visibility !== "visible") {
            return false;
        }
        if (el.closest("[inert]")) {
            return false;
        }
        let modal = null;
        try {
            modal = el.ownerDocument.querySelector("dialog:modal");
        } catch (e) {
            modal = null;
        }
        return !modal || modal.contains(el);
    }

    function intersect(a, b) {
        const x = Math.max(a.x, b.x);
        const y = Math.max(a.y, b.y);
        const r = Math.min(a.x + a.w, b.x + b.w);
        const btm = Math.min(a.y + a.h, b.y + b.h);
        return r > x && btm > y ? {x: x, y: y, w: r - x, h: btm - y} : null;
    }

    function hostOf(doc) {
        try {
            const l = doc.location;
            return (l.host || l.href || "").slice(0, 80);
        } catch (e) {
            return "";
        }
    }

    const round = function (v) {
        return Math.round(v * 10) / 10;
    };

    // Every frame this document can see, in document order (a frame's own frames follow
    // it), as {x, y, w, h: its viewport; v: [x, y, w, h] the part of it on screen, or
    // null; p: the index of the frame it is in (-1: this document); t: the tag of a frame
    // of another site (null: same origin, `host` its host)}. `focus`: the index of the
    // innermost frame the keyboard focus is in (-1: none), `host` this document's.
    function list() {
        owners = [];
        const out = [];
        function walk(root, win, off, clip, parent) {
            for (const el of root.querySelectorAll("*")) {
                if (isFrame(el)) {
                    const b = contentBox(el, win);
                    b.x += off.x;
                    b.y += off.y;
                    const vis = clip && shown(el, win) ? intersect(b, clip) : null;
                    const doc = frameDoc(el);
                    const i = owners.length;
                    owners.push(el);
                    out.push({
                        x: round(b.x), y: round(b.y), w: round(b.w), h: round(b.h),
                        v: vis ? [round(vis.x), round(vis.y), round(vis.w), round(vis.h)] : null,
                        p: parent,
                        t: doc ? null : tag(el),
                        host: doc ? hostOf(doc) : null,
                    });
                    if (doc && doc.defaultView) {
                        walk(doc, doc.defaultView, {x: b.x, y: b.y}, vis, i);
                    }
                }
                if (el.shadowRoot) {
                    walk(el.shadowRoot, win, off, clip, parent);
                }
            }
        }
        walk(document, window, {x: 0, y: 0},
            {x: 0, y: 0, w: window.innerWidth, h: window.innerHeight}, -1);
        let focus = -1;
        let a = deepActive(document);
        while (isFrame(a)) {
            const i = owners.indexOf(a);
            if (i < 0) {
                break;
            }
            focus = i;
            const d = frameDoc(a);
            if (!d) {
                break;
            }
            a = deepActive(d);
        }
        return {frames: out, focus: focus, host: hostOf(document)};
    }

    // Move the keyboard focus into frame `i` of the last `list` (its window's `focus()`,
    // which a frame of another site allows too).
    function focus(i) {
        const el = owners[i];
        if (!el || !el.isConnected || !el.contentWindow) {
            return false;
        }
        el.contentWindow.focus();
        return true;
    }

    // Take the keyboard focus back from a frame to this document.
    function focusMain() {
        const a = deepActive(document);
        if (isFrame(a)) {
            a.blur();
        }
        window.focus();
        return true;
    }

    // Outline a rectangle of the viewport for a moment (the frame that got the focus),
    // in the top layer like the hint labels.
    function flash(x, y, w, h) {
        const d = document.createElement("div");
        d.style.cssText = "position:fixed;inset:auto;left:" + x + "px;top:" + y + "px;width:" +
            w + "px;height:" + h + "px;margin:0;padding:0;box-sizing:border-box;" +
            "border:3px solid #f5a623;border-radius:2px;background:rgba(245,166,35,0.12);" +
            "pointer-events:none;z-index:2147483647;overflow:visible;display:block;";
        if (typeof d.showPopover === "function") {
            d.setAttribute("popover", "manual");
        }
        (document.documentElement || document.body).appendChild(d);
        try {
            d.showPopover();
        } catch (e) {
            // No popovers: the z-index applies.
        }
        setTimeout(function () {
            d.remove();
        }, 600);
        return true;
    }

    // The frame element of this document (or of one of its same-origin frames) that
    // carries tag `t` (given by `tag`, here or by `scroll.js`), or null.
    function owner(t) {
        for (const el of owners) {
            if (el[KEY] === t && el.isConnected) {
                return el;
            }
        }
        let found = null;
        function walk(root) {
            for (const el of root.querySelectorAll("*")) {
                if (found) {
                    return;
                }
                if (isFrame(el)) {
                    if (el[KEY] === t) {
                        found = el;
                        return;
                    }
                    const d = frameDoc(el);
                    if (d) {
                        walk(d);
                    }
                }
                if (el.shadowRoot) {
                    walk(el.shadowRoot);
                }
            }
        }
        walk(document);
        return found;
    }

    window.__ermine_frames = {
        list: list,
        focus: focus,
        focusMain: focusMain,
        flash: flash,
        tag: tag,
        owner: owner,
    };
})();
