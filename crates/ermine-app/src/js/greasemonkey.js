// Ermine greasemonkey runtime, installed per tab for every new document. The script table
// is filled in by the shell (`__ERMINE_SCRIPTS__`); each entry carries its URL patterns as
// regular expressions and its source. Provides the GM_* API in the spirit of qutebrowser's
// greasemonkey_wrapper.js: values in localStorage, GM_xmlhttpRequest over XMLHttpRequest
// (same-origin rules apply), GM_openInTab through window.open.
(function () {
    const SCRIPTS = __ERMINE_SCRIPTS__;
    const HANDLER_VERSION = "__ERMINE_VERSION__";
    if (!SCRIPTS.length) {
        return;
    }
    const href = window.location.href;
    // Ermine's own pages are privileged (their links carry the page-action token): no
    // user script runs there, whatever its @include says (nor in an about:blank frame
    // that inherits such a page's origin). Nor in Chromium's (the PDF viewer is an
    // extension frame, which a cross-site frame's session reaches).
    const own = /^(ermine|qute|chrome|chrome-extension|devtools):/i;
    if (own.test(href) || own.test(String(window.origin))) {
        return;
    }
    const inFrame = window.top !== window;

    function anyMatches(patterns) {
        for (const p of patterns) {
            try {
                if (new RegExp(p).test(href)) {
                    return true;
                }
            } catch (e) {
                console.error("ermine greasemonkey: bad pattern", p, e);
            }
        }
        return false;
    }

    function applies(s) {
        if (s.noframes && inFrame) {
            return false;
        }
        if (anyMatches(s.excludes) || anyMatches(s.excludeMatches)) {
            return false;
        }
        return anyMatches(s.includes) || anyMatches(s.matches);
    }

    function storageKey(s, key) {
        return "ermine-gm/" + s.namespace + "/" + s.name + "/" + key;
    }

    function makeApi(s) {
        const prefix = storageKey(s, "");
        const GM_info = {
            script: {
                name: s.name,
                namespace: s.namespace,
                version: s.version,
                description: s.description,
                includes: s.includes,
                excludes: s.excludes,
                matches: s.matches,
                runAt: s.runAt,
            },
            scriptMetaStr: "",
            scriptHandler: "Ermine",
            version: HANDLER_VERSION,
        };
        function GM_getValue(key, def) {
            try {
                const raw = localStorage.getItem(storageKey(s, key));
                return raw === null ? def : JSON.parse(raw);
            } catch (e) {
                return def;
            }
        }
        function GM_setValue(key, value) {
            try {
                localStorage.setItem(storageKey(s, key), JSON.stringify(value));
            } catch (e) {
                console.error("ermine greasemonkey: GM_setValue failed", e);
            }
        }
        function GM_deleteValue(key) {
            try {
                localStorage.removeItem(storageKey(s, key));
            } catch (e) {
                // ignore
            }
        }
        function GM_listValues() {
            const out = [];
            try {
                for (let i = 0; i < localStorage.length; ++i) {
                    const k = localStorage.key(i);
                    if (k && k.startsWith(prefix)) {
                        out.push(k.slice(prefix.length));
                    }
                }
            } catch (e) {
                // ignore
            }
            return out;
        }
        function GM_addStyle(css) {
            const style = document.createElement("style");
            style.textContent = css;
            (document.head || document.documentElement).appendChild(style);
            return style;
        }
        function GM_openInTab(url) {
            return window.open(url, "_blank");
        }
        function GM_xmlhttpRequest(details) {
            const xhr = new XMLHttpRequest();
            xhr.open(details.method || "GET", details.url, !details.synchronous,
                details.user, details.password);
            if (details.headers) {
                for (const h in details.headers) {
                    try {
                        xhr.setRequestHeader(h, details.headers[h]);
                    } catch (e) {
                        // forbidden header
                    }
                }
            }
            if (details.responseType) {
                xhr.responseType = details.responseType;
            }
            if (details.timeout) {
                xhr.timeout = details.timeout;
            }
            const wrap = function (cb) {
                return function () {
                    if (!cb) {
                        return;
                    }
                    cb({
                        status: xhr.status,
                        statusText: xhr.statusText,
                        responseText: xhr.responseType === "" || xhr.responseType === "text" ? xhr.responseText : "",
                        response: xhr.response,
                        responseHeaders: xhr.getAllResponseHeaders(),
                        readyState: xhr.readyState,
                        finalUrl: xhr.responseURL,
                        context: details.context,
                    });
                };
            };
            xhr.onload = wrap(details.onload);
            xhr.onerror = wrap(details.onerror);
            xhr.onabort = wrap(details.onabort);
            xhr.ontimeout = wrap(details.ontimeout);
            xhr.onreadystatechange = wrap(details.onreadystatechange);
            xhr.send(details.data || null);
            return {abort: function () { xhr.abort(); }};
        }
        const GM = {
            info: GM_info,
            getValue: function (k, d) { return Promise.resolve(GM_getValue(k, d)); },
            setValue: function (k, v) { GM_setValue(k, v); return Promise.resolve(); },
            deleteValue: function (k) { GM_deleteValue(k); return Promise.resolve(); },
            listValues: function () { return Promise.resolve(GM_listValues()); },
            addStyle: GM_addStyle,
            openInTab: GM_openInTab,
            xmlHttpRequest: GM_xmlhttpRequest,
            registerMenuCommand: function () {},
            notification: function (text) { console.log("[" + s.name + "] " + text); },
            log: function () { console.log.apply(console, arguments); },
        };
        return {
            GM_info: GM_info,
            GM_getValue: GM_getValue,
            GM_setValue: GM_setValue,
            GM_deleteValue: GM_deleteValue,
            GM_listValues: GM_listValues,
            GM_addStyle: GM_addStyle,
            GM_openInTab: GM_openInTab,
            GM_xmlhttpRequest: GM_xmlhttpRequest,
            GM_registerMenuCommand: function () {},
            GM_getResourceText: function () { return ""; },
            GM_getResourceURL: function () { return ""; },
            GM_log: function () { console.log.apply(console, arguments); },
            GM_notification: GM.notification,
            GM: GM,
            unsafeWindow: window,
        };
    }

    function run(s) {
        const api = makeApi(s);
        const names = Object.keys(api);
        const values = names.map(function (n) { return api[n]; });
        try {
            const fn = new Function(names.join(","), s.source + "\n//# sourceURL=ermine-greasemonkey/" + encodeURIComponent(s.name) + ".js");
            fn.apply(window, values);
        } catch (e) {
            console.error("ermine greasemonkey: " + s.name + " failed:", e);
        }
    }

    function schedule(s) {
        if (s.runAt === "document-start") {
            run(s);
        } else if (s.runAt === "document-idle") {
            if (document.readyState === "complete") {
                run(s);
            } else {
                window.addEventListener("load", function () { run(s); }, {once: true});
            }
        } else {
            if (document.readyState !== "loading") {
                run(s);
            } else {
                document.addEventListener("DOMContentLoaded", function () { run(s); }, {once: true});
            }
        }
    }

    for (const s of SCRIPTS) {
        if (applies(s)) {
            schedule(s);
        }
    }
})();
