// Ermine's clipboard guard, page side (`content.safety.clipboard`). Wraps the ways a page
// writes the clipboard: `navigator.clipboard.writeText`/`write`,
// `document.execCommand('copy'|'cut')` and `setData` in a copy or cut event. A write
// without user activation (no click or key just now) is refused here. Any other write goes
// ahead and its text is reported to the browser process (`__ermine:KEY:clip:write:HREF
// TEXT`, or `clip:shown:HREF TEXT` when the page shows that text; HREF is the document's
// address, a cross-site frame's own), which decides (ermine_core::safety::clickfix) and
// takes a command for the Run box or a terminal back off the clipboard. The report follows
// the write, so the clipboard already holds the text when the shell looks.
//
// Unlike Ermine's other page scripts this one runs in the page's own world
// (`shell/world.rs`): it changes what the page's calls do, and a page calls its own
// world's functions. So it leaves no global, runs once per document (before the page's
// scripts), keeps the browser's functions and getters it relies on from before the page
// could replace them, and the replaced functions are proxies of the originals whose
// `Function.prototype.toString` is the original's text (as `farble.js` does). KEY (filled
// in by the shell) is a secret of this run: the page cannot read it, so it cannot send
// these reports itself.
(function () {
    "use strict";
    var apply = Reflect.apply;
    var getDesc = Object.getOwnPropertyDescriptor;
    var defProp = Object.defineProperty;
    var getProto = Object.getPrototypeOf;
    var Px = Proxy;
    var WM = WeakMap;
    var wmGet = WM.prototype.get;
    var wmSet = WM.prototype.set;
    var con = console;
    var log = con.log;
    var then = Promise.prototype.then;
    var reject = Promise.reject;
    var P = Promise;
    var str = String;
    var slice = String.prototype.slice;
    var replace = String.prototype.replace;
    var trim = String.prototype.trim;
    var lower = String.prototype.toLowerCase;
    var indexOf = String.prototype.indexOf;
    var arrIndexOf = Array.prototype.indexOf;
    var reTest = RegExp.prototype.test;
    var setT = setTimeout;
    var W = window;
    var doc = document;
    var loc = location;
    var getSel = W.getSelection;
    var selText = W.Selection && Selection.prototype.toString;

    // A getter of `proto`'s, as a function of the object (null when there is none).
    function getter(proto, name) {
        var d = proto && getDesc(proto, name);
        var g = d && d.get;
        return g ? function (o) { return apply(g, o, []); } : null;
    }
    var ua = navigator.userActivation;
    var uaActive = ua && getter(getProto(ua), "isActive");
    var eventOf = getter(W, "event");
    var bodyOf = getter(Document.prototype, "body");
    var activeOf = getter(Document.prototype, "activeElement");
    var tagOf = getter(Element.prototype, "tagName");
    var innerTextOf = getter(HTMLElement.prototype, "innerText");
    var typeOf = getter(Event.prototype, "type");
    var field = {
        INPUT: [HTMLInputElement.prototype],
        TEXTAREA: [HTMLTextAreaElement.prototype],
    };
    for (var k in field) {
        var p = field[k][0];
        field[k] = [getter(p, "value"), getter(p, "selectionStart"), getter(p, "selectionEnd")];
    }

    var fnToString = Function.prototype.toString;
    var natives = new WM();
    function wrap(orig, fn) {
        var p = new Px(orig, {
            apply: function (target, self, args) {
                return fn(target, self, args);
            },
        });
        apply(wmSet, natives, [p, apply(fnToString, orig, [])]);
        return p;
    }
    // `fn(orig, self, args)` replaces method `name` of `obj`.
    function hook(obj, name, fn) {
        var d = obj && getDesc(obj, name);
        if (!d || typeof d.value !== "function") {
            return;
        }
        d.value = wrap(d.value, fn);
        defProp(obj, name, d);
    }
    hook(Function.prototype, "toString", function (orig, self, args) {
        var s = apply(wmGet, natives, [self]);
        return s !== undefined ? s : apply(orig, self, args);
    });

    function say(msg) {
        apply(log, con, [msg]);
    }
    function active() {
        return !uaActive || uaActive(ua);
    }
    function squeeze(s) {
        return apply(trim, apply(replace, str(s), [/\s+/g, " "]), []);
    }
    // Whether the page shows the copied text (a copy button next to a code block): only
    // then is `clip:shown:` reported, which the shell treats more leniently.
    function shown(text) {
        var t = squeeze(text);
        var body = bodyOf ? bodyOf(doc) : doc.body;
        if (!t.length || !body) {
            return false;
        }
        return apply(indexOf, squeeze(innerTextOf ? innerTextOf(body) : body.innerText), [t]) >= 0;
    }
    function post(text) {
        var kind = shown(text) ? "shown:" : "write:";
        say("__ermine:clip:" + kind + loc.href + " " + apply(slice, str(text), [0, 8192]));
    }
    function refused() {
        say("__ermine:clip:refused");
        return new DOMException("Ermine refused a clipboard write without user activation", "NotAllowedError");
    }
    var C = W.Clipboard && Clipboard.prototype;
    hook(C, "writeText", function (orig, self, args) {
        if (!active()) {
            return apply(reject, P, [refused()]);
        }
        var text = args[0];
        var p = apply(orig, self, args);
        apply(then, p, [function () { post(text); }, function () {}]);
        return p;
    });
    hook(C, "write", function (orig, self, args) {
        if (!active()) {
            return apply(reject, P, [refused()]);
        }
        var items = args[0];
        var p = apply(orig, self, args);
        apply(then, p, [function () {
            for (var i = 0; items && i < items.length; i++) {
                if (items[i].types && apply(arrIndexOf, items[i].types, ["text/plain"]) >= 0) {
                    items[i].getType("text/plain").then(function (b) { return b.text(); }).then(post, function () {});
                }
            }
        }, function () {}]);
        return p;
    });
    // What a copy or cut takes: the focused field's selected text, else the selection.
    function selected() {
        var el = activeOf ? activeOf(doc) : doc.activeElement;
        var f = el && field[tagOf ? tagOf(el) : el.tagName];
        if (f && f[0] && f[1] && f[2]) {
            var start = f[1](el);
            if (start !== null) {
                return apply(slice, str(f[0](el)), [start, f[2](el)]);
            }
        }
        var sel = getSel ? apply(getSel, W, []) : null;
        return sel ? (selText ? apply(selText, sel, []) : str(sel)) : "";
    }
    hook(Document.prototype, "execCommand", function (orig, self, args) {
        var c = apply(lower, str(args[0]), []);
        if (c !== "copy" && c !== "cut") {
            return apply(orig, self, args);
        }
        if (!active()) {
            refused();
            return false;
        }
        var text = selected();
        var r = apply(orig, self, args);
        setT(function () { post(text); }, 50);
        return r;
    });
    hook(DataTransfer.prototype, "setData", function (orig, self, args) {
        var e = eventOf ? eventOf(W) : W.event;
        var t = e && (typeOf ? typeOf(e) : e.type);
        if ((t === "copy" || t === "cut") && apply(reTest, /text/i, [str(args[0])])) {
            if (!active()) {
                refused();
                return;
            }
            var data = args[1];
            setT(function () { post(data); }, 50);
        }
        return apply(orig, self, args);
    });
})();
