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

    function sel() {
        return window.getSelection();
    }

    function ensureCaret() {
        if (caret && caret.isConnected) {
            return caret;
        }
        caret = document.createElement("div");
        caret.id = "ermine-caret";
        caret.style.cssText =
            "position:absolute;width:2px;background:#000;pointer-events:none;" +
            "z-index:2147483647;margin:0;padding:0;border:0;";
        (document.documentElement || document.body).appendChild(caret);
        return caret;
    }

    function focusRect() {
        const s = sel();
        if (!s || s.rangeCount === 0) {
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
        if (rect.height === 0 && s.focusNode && s.focusNode.nodeType === 1) {
            rect = s.focusNode.getBoundingClientRect();
        }
        return rect;
    }

    function updateCaret() {
        if (!active) {
            return;
        }
        const rect = focusRect();
        const c = ensureCaret();
        if (!rect || (rect.height === 0 && rect.width === 0)) {
            c.style.display = "none";
            return;
        }
        c.style.display = "";
        c.style.left = (rect.left + window.scrollX) + "px";
        c.style.top = (rect.top + window.scrollY) + "px";
        c.style.height = Math.max(rect.height, 14) + "px";
        // Keep the caret in view, as a text editor would.
        if (rect.top < 0 || rect.bottom > window.innerHeight) {
            window.scrollBy(0, rect.top - window.innerHeight / 2);
        }
        if (rect.left < 0 || rect.right > window.innerWidth) {
            window.scrollBy(rect.left - window.innerWidth / 2, 0);
        }
    }

    // First text position in the viewport, else the document start.
    function initialPosition() {
        const walker = document.createTreeWalker(document.body || document.documentElement,
            NodeFilter.SHOW_TEXT, {
                acceptNode: function (node) {
                    if (!node.nodeValue.trim()) {
                        return NodeFilter.FILTER_REJECT;
                    }
                    const el = node.parentElement;
                    if (!el) {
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
            const text = node.nodeValue;
            let off = 0;
            while (off < text.length && /\s/.test(text[off])) {
                off += 1;
            }
            return {node: node, offset: off};
        }
        return {node: document.body || document.documentElement, offset: 0};
    }

    function enable() {
        active = true;
        selecting = false;
        lineMode = false;
        const s = sel();
        if (s.rangeCount === 0 || s.isCollapsed) {
            const p = initialPosition();
            try {
                s.collapse(p.node, p.offset);
            } catch (e) {
                // nothing selectable
            }
        }
        updateCaret();
        return true;
    }

    function disable() {
        active = false;
        selecting = false;
        lineMode = false;
        if (caret) {
            caret.remove();
            caret = null;
        }
        const s = sel();
        if (s && s.rangeCount > 0) {
            s.removeAllRanges();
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

    function toggleSelection(line) {
        const s = sel();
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
        return selecting;
    }

    function dropSelection() {
        const s = sel();
        if (s.rangeCount > 0) {
            s.collapse(s.focusNode, s.focusOffset);
        }
        selecting = false;
        lineMode = false;
        updateCaret();
        return true;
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

    window.__ermine_caret = {
        enable: enable,
        disable: disable,
        move: move,
        toBoundary: toBoundary,
        toggleSelection: toggleSelection,
        dropSelection: dropSelection,
        reverseSelection: reverseSelection,
        selectedText: selectedText,
        selectedLink: selectedLink,
        selecting: function () { return selecting; },
    };
})();
