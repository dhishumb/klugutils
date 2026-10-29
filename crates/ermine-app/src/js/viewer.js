// Ermine's JSON and Markdown viewers, page side (`shell/viewer.rs`), installed only in
// documents the viewers take (ordinary pages get a one-line probe, `PROBE_JS`). Chromium
// shows a text document (JSON, Markdown, plain text) as one <pre> in the body. `text`
// returns the <pre>'s text, `part` collects the HTML rendered in Rust (ermine-core's
// `viewer`) piece by piece, `show` puts it in front of the <pre>. The <pre> stays: the
// viewer's stylesheet hides it until the Raw checkbox is ticked, so Raw needs no script
// (sandboxed documents run none). Everything here runs through DevTools
// `Runtime.evaluate`, which a page's CSP does not restrict.
(function () {
    if (window.__ermine_viewer) {
        return;
    }
    // The document's <pre> when the body is only that (plus the container of Chromium's
    // own JSON pretty-print checkbox), else null.
    function source() {
        var body = document.body;
        if (!body || document.getElementById("ermine-viewer")) {
            return null;
        }
        var pre = null;
        for (var el = body.firstElementChild; el; el = el.nextElementSibling) {
            if (el.tagName === "PRE" && !pre) {
                pre = el;
            } else if (!el.classList.contains("json-formatter-container")) {
                return null;
            }
        }
        return pre;
    }
    function here() {
        return location.href.split("#")[0];
    }
    var parts = [];
    window.__ermine_viewer = {
        // The <pre>'s text, or null: not a text document (any more), or longer than
        // `max` UTF-16 units.
        text: function (url, max) {
            var pre = source();
            if (!pre || here() !== url.split("#")[0]) {
                return null;
            }
            var text = pre.textContent;
            return text.length > max ? null : text;
        },
        // A piece of the rendered HTML (the shell sends it in pieces of 1 MB); false
        // when this is no longer the document it was rendered from.
        part: function (url, piece) {
            if (!source() || here() !== url.split("#")[0]) {
                return false;
            }
            parts.push(piece);
            return true;
        },
        show: function (url, css) {
            var pre = source();
            var html = parts.join("");
            parts = [];
            if (!pre || here() !== url.split("#")[0]) {
                return false;
            }
            var box = document.createElement("div");
            box.id = "ermine-viewer";
            try {
                box.innerHTML = html;
            } catch (e) {
                // Trusted Types: a policy of our own, if the page allows one.
                var policy = trustedTypes.createPolicy("ermine-viewer", {
                    createHTML: function (s) { return s; },
                });
                box.innerHTML = policy.createHTML(html);
            }
            var sheet = new CSSStyleSheet();
            sheet.replaceSync(css);
            document.adoptedStyleSheets = document.adoptedStyleSheets.concat([sheet]);
            document.body.insertBefore(box, document.body.firstChild);
            // The fragment pointed into the raw text; now it may name a heading.
            try {
                var target = location.hash.length > 1
                    && document.getElementById(decodeURIComponent(location.hash.slice(1)));
                if (target) {
                    target.scrollIntoView();
                }
            } catch (e) {
                // A malformed fragment: stay at the top.
            }
            return true;
        },
    };
})();
