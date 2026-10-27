// Ermine `edit-text`, page side: read the focused form field (also inside same-origin
// frames) and write the edited text back into it. Installed under `window.__ermine_editor`;
// prefixed to every call, so the guard keeps it idempotent.
(function () {
    if (window.__ermine_editor) {
        return;
    }

    const EDITABLE_INPUT_TYPES = [
        "text", "email", "url", "tel", "number", "password", "search", "date", "time",
        "datetime", "datetime-local", "month", "week",
    ];

    function tagName(elem) {
        return typeof elem.tagName === "string" ? elem.tagName.toLowerCase() : "";
    }

    function isWritable(elem) {
        return !elem.disabled && !elem.readOnly;
    }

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
        return tag === "textarea" && isWritable(elem);
    }

    // The focused element, descending into same-origin frames.
    function focused() {
        let elem = document.activeElement;
        while (elem && (tagName(elem) === "iframe" || tagName(elem) === "frame")) {
            try {
                const doc = elem.contentDocument;
                if (!doc || !doc.activeElement) {
                    break;
                }
                elem = doc.activeElement;
            } catch (e) {
                break;
            }
        }
        if (!elem || elem === document.body || elem === document.documentElement) {
            return null;
        }
        return elem;
    }

    let current = null;

    // {focused, editable, value, caret}; remembers the element for `set`.
    function get() {
        const elem = focused();
        if (!elem) {
            return {focused: false};
        }
        current = elem;
        if (!isEditable(elem)) {
            return {focused: true, editable: false};
        }
        let value = "";
        let caret = null;
        if (elem.isContentEditable) {
            value = elem.innerText;
        } else {
            value = typeof elem.value === "string" ? elem.value : "";
            if (typeof elem.selectionStart === "number") {
                caret = elem.selectionStart;
            }
        }
        return {focused: true, editable: true, value: value, caret: caret};
    }

    // "ok" | "vanished"
    function set(text) {
        const elem = current;
        if (!elem || !elem.isConnected) {
            return "vanished";
        }
        if (elem.isContentEditable) {
            elem.innerText = text;
        } else {
            elem.value = text;
        }
        elem.dispatchEvent(new Event("input", {bubbles: true}));
        elem.dispatchEvent(new Event("change", {bubbles: true}));
        return "ok";
    }

    window.__ermine_editor = {get: get, set: set};
})();
