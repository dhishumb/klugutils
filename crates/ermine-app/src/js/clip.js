// Ermine's clipboard guard, page side (`content.safety.clipboard`). Wraps the ways a page
// writes the clipboard: `navigator.clipboard.writeText`/`write`,
// `document.execCommand('copy'|'cut')` and `setData` in a copy or cut event. A write
// without user activation (no click or key just now) is refused here. Any other write goes
// ahead and its text is reported to the browser process (`__ermine:clip:write:HREF TEXT`,
// or `clip:shown:HREF TEXT` when the page shows that text; HREF is the document's address,
// a cross-site frame's own),
// which decides (ermine_core::safety::clickfix) and takes a command for the Run box or a
// terminal back off the clipboard. The report follows the write, so the clipboard already
// holds the text when the shell looks.
(function () {
    if (window.__ermine_clip) {
        return;
    }
    window.__ermine_clip = true;
    var ua = navigator.userActivation;
    function active() {
        return !ua || ua.isActive;
    }
    function squeeze(s) {
        return String(s).replace(/\s+/g, " ").trim();
    }
    // Whether the page shows the copied text (a copy button next to a code block): only
    // then is `clip:shown:` reported, which the shell treats more leniently.
    function shown(text) {
        var t = squeeze(text);
        return t.length > 0 && !!document.body && squeeze(document.body.innerText).indexOf(t) >= 0;
    }
    function post(text) {
        var kind = shown(text) ? "shown:" : "write:";
        console.log("__ermine:clip:" + kind + location.href + " " + String(text).slice(0, 8192));
    }
    function refused() {
        console.log("__ermine:clip:refused");
        return new DOMException("Ermine refused a clipboard write without user activation", "NotAllowedError");
    }
    var C = window.Clipboard && Clipboard.prototype;
    if (C && C.writeText) {
        var writeText = C.writeText;
        C.writeText = function (text) {
            if (!active()) {
                return Promise.reject(refused());
            }
            var p = writeText.apply(this, arguments);
            p.then(function () { post(text); }, function () {});
            return p;
        };
    }
    if (C && C.write) {
        var write = C.write;
        C.write = function (items) {
            if (!active()) {
                return Promise.reject(refused());
            }
            var p = write.apply(this, arguments);
            p.then(function () {
                for (var i = 0; items && i < items.length; i++) {
                    if (items[i].types && items[i].types.indexOf("text/plain") >= 0) {
                        items[i].getType("text/plain").then(function (b) { return b.text(); }).then(post, function () {});
                    }
                }
            }, function () {});
            return p;
        };
    }
    function selected() {
        var el = document.activeElement;
        if (el && (el.tagName === "TEXTAREA" || el.tagName === "INPUT") && el.selectionStart !== null) {
            return el.value.slice(el.selectionStart, el.selectionEnd);
        }
        return String(window.getSelection ? getSelection() : "");
    }
    var exec = Document.prototype.execCommand;
    Document.prototype.execCommand = function (cmd) {
        var c = String(cmd).toLowerCase();
        if (c !== "copy" && c !== "cut") {
            return exec.apply(this, arguments);
        }
        if (!active()) {
            refused();
            return false;
        }
        var text = selected();
        var r = exec.apply(this, arguments);
        setTimeout(function () { post(text); }, 50);
        return r;
    };
    var setData = DataTransfer.prototype.setData;
    DataTransfer.prototype.setData = function (type, data) {
        var e = window.event;
        if (e && (e.type === "copy" || e.type === "cut") && /text/i.test(String(type))) {
            if (!active()) {
                refused();
                return;
            }
            setTimeout(function () { post(data); }, 50);
        }
        return setData.apply(this, arguments);
    };
})();
