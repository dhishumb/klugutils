// Ermine insert-mode signals, page side. Installed in every document, in Ermine's world
// (`shell/world.rs`: the page sees none of it); tells the browser process (through console
// messages it intercepts, `__ermine:KEY:...` with this run's key, which the page cannot
// read) when an editable element gains focus after a click, after load, or by script, and
// when it loses focus. The shell maps these onto input.insert_mode.auto_enter /
// auto_load / auto_leave, as qutebrowser does.
// Focus events are retargeted to the shadow host when they leave a shadow root, so the
// field is read from the event's composed path and the active element is followed into
// open shadow roots.
(function () {
    if (window.__ermine_insert) {
        return;
    }
    window.__ermine_insert = true;
    function editable(el) {
        if (!el || el === document.body) {
            return false;
        }
        var t = el.tagName;
        if (t === "INPUT") {
            var ty = (el.type || "text").toLowerCase();
            return ["button", "checkbox", "radio", "submit", "reset", "file", "image",
                "range", "color", "hidden"].indexOf(ty) < 0;
        }
        return t === "TEXTAREA" || t === "SELECT" || el.isContentEditable === true;
    }
    function target(e) {
        var path = e.composedPath ? e.composedPath() : null;
        return path && path.length ? path[0] : e.target;
    }
    function active() {
        var a = document.activeElement;
        while (a && a.shadowRoot && a.shadowRoot.activeElement) {
            a = a.shadowRoot.activeElement;
        }
        return a;
    }
    // Each document reports for itself. A cross-site frame runs in another renderer, so its
    // messages and the page's race: a document says nothing when the focus left it for
    // another document (`hasFocus`) or went into one of its frames (that frame reports),
    // and a document that gets the focus back on something not editable reports `blur`.
    var inFrame = window.top !== window;
    function frameOwner(el) {
        return !!el && (el.tagName === "IFRAME" || el.tagName === "FRAME");
    }
    var lastClick = 0;
    document.addEventListener("mousedown", function () { lastClick = Date.now(); }, true);
    document.addEventListener("focusin", function (e) {
        if (!editable(target(e))) {
            return;
        }
        var click = Date.now() - lastClick < 1000;
        // A script focusing a field of a frame the user is not in.
        if (inFrame && !click && !document.hasFocus()) {
            return;
        }
        console.log("__ermine:focus:" + (click ? "click" : "auto"));
    }, true);
    function settled() {
        var a = active();
        if (document.hasFocus() && !frameOwner(a) && !editable(a)) {
            console.log("__ermine:blur");
        }
    }
    document.addEventListener("focusout", function (e) {
        var t = target(e);
        if (editable(t) || frameOwner(t)) {
            setTimeout(settled, 0);
        }
    }, true);
    // The focus coming back from a child frame (no element of this document gets a focus
    // event when it lands on something unfocusable), or a frame getting it.
    var childFocused = false;
    window.addEventListener("blur", function () {
        setTimeout(function () { childFocused = document.hasFocus(); }, 0);
    });
    window.addEventListener("focus", function () {
        if (inFrame || childFocused) {
            setTimeout(settled, 0);
        }
        childFocused = false;
    });
    function check() {
        if (editable(active()) && (!inFrame || document.hasFocus())) {
            console.log("__ermine:focus:load");
        }
    }
    window.addEventListener("load", function () { setTimeout(check, 50); });
})();
