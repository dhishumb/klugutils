// Ermine hints, page side. Port of the parts of qutebrowser's webelem.js that hints need
// (visibility test, same-origin frame walk, element serialization) plus the label layer:
// labels are drawn in the page because the web view covers the chrome. The shell decides
// which labels exist and when one fires; this file only finds elements, draws and acts.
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

    // qutebrowser's `is_editable(strict=True)`: what gets focus + insert mode instead of a click.
    function isEditable(elem) {
        const tag = tagName(elem);
        if (elem.isContentEditable && isWritable(elem)) {
            return true;
        }
        const role = elem.getAttribute ? elem.getAttribute("role") : null;
        if ((role === "combobox" || role === "textbox") && isWritable(elem)) {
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

    function resolvedUrl(elem, doc) {
        // HTMLAnchorElement/HTMLAreaElement/HTMLLinkElement .href and media .src are already
        // absolute; SVG <a> has an SVGAnimatedString.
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

    // Find elements matching `selector` in the page and its same-origin frames. Returns the
    // serialized list, or {error} for a bad selector. Resets the element table.
    function find(selector, onlyVisible) {
        elements = [];
        const out = [];
        const docs = [{doc: document, win: window, offset: {x: 0, y: 0}}];
        const frames = document.querySelectorAll("iframe, frame");
        for (const frame of frames) {
            try {
                const doc = frame.contentDocument;
                const win = frame.contentWindow;
                if (!doc || !win) {
                    continue;
                }
                const r = frame.getBoundingClientRect();
                docs.push({doc: doc, win: win, offset: {x: r.left, y: r.top}});
            } catch (e) {
                // Cross-origin frame: not accessible.
            }
        }
        for (const {doc, win, offset} of docs) {
            let elems;
            try {
                elems = doc.querySelectorAll(selector);
            } catch (e) {
                return {error: "Invalid selector: " + e.message};
            }
            for (const elem of elems) {
                if (!onlyVisible || isVisible(elem, win, offset)) {
                    out.push(serialize(elem, offset, doc));
                }
            }
        }
        return out;
    }

    function ensureContainer() {
        if (container && container.isConnected) {
            return container;
        }
        container = document.createElement("div");
        container.id = "ermine-hints";
        container.style.cssText =
            "position:absolute;top:0;left:0;width:0;height:0;overflow:visible;" +
            "pointer-events:none;z-index:2147483647;margin:0;padding:0;border:0;";
        (document.documentElement || document.body).appendChild(container);
        return container;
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
        const sx = window.scrollX;
        const sy = window.scrollY;
        for (const label of labels) {
            const entry = elements[label.id];
            if (!entry) {
                continue;
            }
            const span = document.createElement("span");
            span.setAttribute("data-ermine-hint", String(label.id));
            span.style.cssText =
                "position:absolute;white-space:nowrap;line-height:normal;box-sizing:border-box;" +
                "left:" + (entry.rect.x + sx) + "px;top:" + (entry.rect.y + sy) + "px;" + css;
            setLabelText(span, label.text, label.matched, matchColor);
            if (!label.visible) {
                span.style.display = "none";
            }
            c.appendChild(span);
        }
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

    // Actions on a found element.
    function click(id) {
        const elem = get(id);
        if (!elem) {
            return false;
        }
        elem.focus();
        elem.click();
        return true;
    }

    function focus(id) {
        const elem = get(id);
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
        const r = elem.getBoundingClientRect();
        return {x: r.left + r.width / 2, y: r.top + r.height / 2};
    }

    window.__ermine_hints = {
        find: find,
        draw: draw,
        update: update,
        stop: stop,
        click: click,
        focus: focus,
        removeBlankTarget: removeBlankTarget,
        remove: remove,
        html: html,
        center: center,
    };
})();
