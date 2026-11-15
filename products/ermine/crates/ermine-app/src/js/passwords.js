// Ermine's saved logins, page side (`shell/passwords.rs`). Installed in every document with
// the other page scripts, and prepended to the browser's calls so a document that missed it
// gets it.
//
// Saving: a login being submitted is a form submit with a filled, visible password field
// (or a username-only form, the first step of a two-step sign-in), or a click on a button
// or Enter in a field of a form-less login that is followed by a request (fetch or XHR,
// seen as a resource timing entry) or by leaving the page. The script keeps what the
// fields held and tells the browser `__ermine:KEY:pw:submitted`, nothing more: console
// messages may be logged. It runs in Ermine's world (`shell/world.rs`), so the page sees
// neither `__ermine_pw` nor what it holds, and KEY (this run's) keeps the page from
// sending the signal itself. The browser then takes the values
// with `__ermine_pw.take()` through DevTools in each of the pane's documents and asks
// whether to save them under the origin CEF reports for that frame, never one the page
// names. A page that fakes the signal only makes the browser look.
//
// Filling (`fill`) happens only when the browser calls it, on the user's key press, after
// the browser checked the frame's origin; `fill` checks `location.origin` again in the
// same task, so a frame that navigated meanwhile gets nothing. Values are set with the
// native setter and `input`/`change` events, so React and Angular forms see them.
(function () {
    "use strict";
    if (window.__ermine_pw) {
        return;
    }
    var log = console.log.bind(console);
    var valueDesc = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value");
    var TEXT = { text: 1, email: 1, tel: 1, url: 1 };
    var USERISH = /user|login|e-?mail|account|ident|acct|uid|name/i;
    var TOGGLE = /show|hide|reveal|toggle|visib|eye|peek/i;
    var captured = null;
    var sent = "";

    function type(el) {
        return (el.getAttribute("type") || "text").toLowerCase();
    }
    function isPw(el) {
        return el.tagName === "INPUT" && type(el) === "password";
    }
    function isText(el) {
        return el.tagName === "INPUT" && TEXT.hasOwnProperty(type(el));
    }
    function auto(el) {
        return (el.getAttribute("autocomplete") || "").toLowerCase().split(/\s+/);
    }
    function shown(el) {
        if (!el.isConnected || el.disabled) {
            return false;
        }
        var r = el.getBoundingClientRect();
        if (r.width < 2 || r.height < 2) {
            return false;
        }
        var s = getComputedStyle(el);
        return s.visibility !== "hidden" && s.display !== "none" && parseFloat(s.opacity) > 0.05;
    }
    function userish(el) {
        if (auto(el).indexOf("username") >= 0 || type(el) === "email") {
            return true;
        }
        var words = [el.name, el.id, el.getAttribute("placeholder"), el.getAttribute("aria-label")];
        return USERISH.test(words.join(" "));
    }
    // The inputs under `root` and in its open shadow roots, in document order.
    function inputs(root) {
        var out = [];
        (function walk(r) {
            var all = r.querySelectorAll("*");
            for (var i = 0; i < all.length; i++) {
                if (all[i].tagName === "INPUT") {
                    out.push(all[i]);
                }
                if (all[i].shadowRoot) {
                    walk(all[i].shadowRoot);
                }
            }
        })(root);
        return out;
    }
    function formInputs(form) {
        var out = inputs(form);
        for (var i = 0; i < form.elements.length; i++) {
            var e = form.elements[i];
            if (e.tagName === "INPUT" && out.indexOf(e) < 0) {
                out.push(e);
            }
        }
        return out;
    }
    // The login fields among `els`: the password (the filled one; of a sign-up or change
    // form, the new one) and the username field (`autocomplete=username`, else the nearest
    // visible text field before the first password field).
    function pick(els) {
        var pws = els.filter(function (e) { return isPw(e) && shown(e); });
        var filled = pws.filter(function (e) { return e.value; });
        var pw = null;
        if (filled.length) {
            var fresh = filled.filter(function (e) { return auto(e).indexOf("new-password") >= 0; });
            pw = fresh.length ? fresh[fresh.length - 1] : filled[0];
            var n = filled.length;
            if (!fresh.length && n >= 2 && filled[n - 1].value === filled[n - 2].value) {
                pw = filled[n - 1];
            }
        } else if (pws.length) {
            pw = pws[0];
        }
        var user = null;
        for (var i = 0; i < els.length && !user; i++) {
            if (!isPw(els[i]) && auto(els[i]).indexOf("username") >= 0) {
                user = els[i];
            }
        }
        if (!user) {
            var end = pws.length ? els.indexOf(pws[0]) : els.length;
            for (var j = end - 1; j >= 0 && !user; j--) {
                if (isText(els[j]) && shown(els[j])) {
                    user = els[j];
                }
            }
        }
        return { pw: pw, user: user };
    }
    // What a login form holds now: {user, pass}, or null. `userOnly`: a form without a
    // password field whose one field looks like a username counts (the first step).
    function grab(els, userOnly) {
        var f = pick(els);
        var user = f.user ? f.user.value : "";
        var pass = f.pw ? f.pw.value : "";
        if (!pass && (!userOnly || f.pw || !f.user || !user || !userish(f.user))) {
            return null;
        }
        return { user: user, pass: pass };
    }
    function signal(c) {
        var key = c.user + "\n" + c.pass;
        if (key === sent) {
            return;
        }
        sent = key;
        captured = c;
        log("__ermine:pw:submitted");
    }
    function hasPassword() {
        return !!document.querySelector("input[type=password i]");
    }

    document.addEventListener("submit", function (e) {
        var form = e.target;
        if (form && form.tagName === "FORM") {
            var c = grab(formInputs(form), true);
            if (c) {
                signal(c);
            }
        }
    }, true);

    // A form-less login: armed by a click or Enter, sent when a request follows within
    // 10 s or the page is left.
    var pending = null;
    var observer = null;
    var timer = 0;
    function stop() {
        if (observer) {
            observer.disconnect();
            observer = null;
        }
        clearTimeout(timer);
        window.removeEventListener("beforeunload", commit, true);
    }
    function commit() {
        var p = pending;
        pending = null;
        stop();
        if (p) {
            signal(p.c);
        }
    }
    function arm(inShadow) {
        if (!inShadow && !hasPassword()) {
            return;
        }
        var c = grab(inputs(document), false);
        if (!c) {
            return;
        }
        pending = { c: c, at: performance.now() };
        stop();
        window.addEventListener("beforeunload", commit, true);
        timer = setTimeout(function () { pending = null; stop(); }, 10000);
        if (!window.PerformanceObserver) {
            return;
        }
        try {
            observer = new PerformanceObserver(function (list) {
                var es = list.getEntries();
                for (var i = 0; i < es.length; i++) {
                    var t = es[i].initiatorType;
                    if ((t === "fetch" || t === "xmlhttprequest") && pending && es[i].startTime >= pending.at - 1) {
                        return commit();
                    }
                }
            });
            observer.observe({ type: "resource" });
        } catch (err) {
            observer = null;
        }
    }
    function pathOf(e) {
        return e.composedPath ? e.composedPath() : [e.target];
    }
    function buttonish(el) {
        if (!el || !el.tagName) {
            return false;
        }
        var t = el.tagName;
        return t === "BUTTON" || t === "A" || (t === "INPUT" && /^(submit|button|image)$/.test(type(el))) ||
            (el.getAttribute && el.getAttribute("role") === "button");
    }
    document.addEventListener("click", function (e) {
        var path = pathOf(e);
        var b = null;
        for (var i = 0; i < path.length && i < 8 && !b; i++) {
            if (buttonish(path[i])) {
                b = path[i];
            }
        }
        if (!b) {
            return;
        }
        var words = [b.textContent, b.getAttribute("aria-label"), b.getAttribute("title"), b.value];
        if (TOGGLE.test(words.join(" ").slice(0, 200))) {
            return;
        }
        // A form's submit button: its submit event reports the login.
        if (b.form && b.tagName !== "A" && (b.type === "submit" || b.type === "image")) {
            return;
        }
        arm(path[0].getRootNode && path[0].getRootNode() !== document);
    }, true);
    document.addEventListener("keydown", function (e) {
        if (e.key !== "Enter" || e.isComposing) {
            return;
        }
        var t = pathOf(e)[0];
        if (t && t.tagName === "INPUT" && (isPw(t) || isText(t))) {
            arm(t.getRootNode && t.getRootNode() !== document);
        }
    }, true);

    // The documents to look at: this one and its same-origin frames, depth first.
    function docs() {
        var out = [];
        (function walk(w) {
            var d = null;
            try {
                if (w.location.origin === location.origin) {
                    d = w.document;
                }
            } catch (err) {}
            if (!d) {
                return;
            }
            out.push(d);
            for (var i = 0; i < w.frames.length; i++) {
                walk(w.frames[i]);
            }
        })(window);
        return out;
    }
    function active(d) {
        var a = d.activeElement;
        while (a && a.shadowRoot && a.shadowRoot.activeElement) {
            a = a.shadowRoot.activeElement;
        }
        return a;
    }
    // The focused login field of a document that has the focus, else null.
    function focusedField() {
        var ds = docs();
        for (var i = 0; i < ds.length; i++) {
            var a = active(ds[i]);
            if (ds[i].hasFocus() && a && (isPw(a) || isText(a))) {
                return a;
            }
        }
        return null;
    }
    // The fields to fill or read: the focused field's form (or its document), else the
    // first document with a visible password field or a username-like field.
    function scope() {
        var f = focusedField();
        if (f) {
            return { focus: f, els: f.form ? formInputs(f.form) : inputs(f.getRootNode() === f.ownerDocument ? f.ownerDocument : f.getRootNode()) };
        }
        var ds = docs();
        for (var i = 0; i < ds.length; i++) {
            var els = inputs(ds[i]);
            var p = pick(els);
            if (p.pw || (p.user && userish(p.user) && shown(p.user))) {
                var form = (p.pw || p.user).form;
                return { focus: null, els: form ? formInputs(form) : els };
            }
        }
        return null;
    }
    function set(el, v) {
        var w = el.ownerDocument.defaultView;
        var d = w === window ? valueDesc : Object.getOwnPropertyDescriptor(w.HTMLInputElement.prototype, "value");
        el.focus();
        if (d && d.set) {
            d.set.call(el, v);
        } else {
            el.value = v;
        }
        el.dispatchEvent(new w.Event("input", { bubbles: true, composed: true }));
        el.dispatchEvent(new w.Event("change", { bubbles: true }));
    }

    var api = {
        // The login last submitted in this document or its same-origin frames, once.
        take: function () {
            var c = captured;
            captured = null;
            if (c) {
                return { user: c.user, pass: c.pass, origin: location.origin };
            }
            var ds = docs();
            for (var i = 1; i < ds.length; i++) {
                var other = ds[i].defaultView.__ermine_pw;
                var r = other && other.take();
                if (r) {
                    return r;
                }
            }
            return null;
        },
        // What a fill would find here: {origin, focus (a login field has the focus),
        // form (there is a login form)}.
        probe: function () {
            var f = focusedField();
            return { origin: location.origin, focus: !!f, form: !!(f || scope()) };
        },
        // The login form's values now (`:password-save`), or null.
        read: function () {
            var s = scope();
            var c = s && grab(s.els, true);
            return c ? { user: c.user, pass: c.pass, origin: location.origin } : null;
        },
        // Fill the login form if this document is still `origin`'s. Says what it filled.
        fill: function (origin, user, pass, userOnly) {
            if (location.origin !== origin) {
                return "origin";
            }
            var s = scope();
            if (!s) {
                return "no form";
            }
            var p = pick(s.els);
            if (s.focus && isPw(s.focus)) {
                p.pw = s.focus;
            } else if (s.focus && isText(s.focus)) {
                p.user = s.focus;
            }
            var did = [];
            if (p.user && user && shown(p.user)) {
                set(p.user, user);
                did.push("username");
            }
            if (!userOnly && p.pw && pass) {
                set(p.pw, pass);
                did.push("password");
            }
            return did.length ? did.join(" and ") : "nothing";
        },
    };
    Object.freeze(api);
    Object.defineProperty(window, "__ermine_pw", { value: api });
})();
