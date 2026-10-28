// Ermine insert-mode signals, page side. Installed in every document; tells the browser
// process (through console messages it intercepts) when an editable element gains focus
// after a click, after load, or by script, and when it loses focus. The shell maps these
// onto input.insert_mode.auto_enter / auto_load / auto_leave, as qutebrowser does.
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
    var lastClick = 0;
    document.addEventListener("mousedown", function () { lastClick = Date.now(); }, true);
    document.addEventListener("focusin", function (e) {
        if (editable(target(e))) {
            console.log("__ermine:focus:" + (Date.now() - lastClick < 1000 ? "click" : "auto"));
        }
    }, true);
    document.addEventListener("focusout", function (e) {
        if (editable(target(e))) {
            setTimeout(function () {
                if (!editable(active())) {
                    console.log("__ermine:blur");
                }
            }, 0);
        }
    }, true);
    function check() {
        if (editable(active())) {
            console.log("__ermine:focus:load");
        }
    }
    window.addEventListener("load", function () { setTimeout(check, 50); });
})();
