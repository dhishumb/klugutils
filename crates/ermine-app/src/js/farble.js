// Ermine fingerprinting protection (`content.fingerprinting`), page side: Brave's
// "farbling". Installed first in every document of a tab and its cross-site frames, so it
// runs before any script of the page. The shell fills in the configuration (the
// `/*CONFIG*/` literal): `k` the key (four 32-bit words, new every run and per private
// window), `d` the global level (0 off, 1 standard, 2 strict), `r` the per-site rules
// `[scheme, hostKind (0 any, 1 exact, 2 with subdomains), host, port, level]` (first
// match wins), `s` and `p` the lists of `ermine_core::fingerprint::site`, whose rules
// `siteOf` repeats.
//
// Everything lives in this closure: the page sees no global, and the replaced functions
// are proxies of the originals (same `name`, `length`, property attributes, no
// `prototype`), whose `Function.prototype.toString` is the original's text.
//
// Noise is only ever added to what the page reads back (a copy, or the caller's own
// buffer), never to what is drawn or played, except an AudioBuffer's samples, which
// `getChannelData` hands out as the buffer itself: they move by less than 2^-15, far
// below hearing.
(function (C) {
    "use strict";
    var W = window;
    var loc = W.location;
    if (/^(chrome|chrome-extension|chrome-untrusted|devtools|ermine|qute):$/.test(loc.protocol)) {
        return;
    }
    var apply = Reflect.apply;
    var defProp = Object.defineProperty;
    var getDesc = Object.getOwnPropertyDescriptor;
    var imul = Math.imul;
    var floor = Math.floor;
    var Px = Proxy;
    var WM = WeakMap;
    var wmGet = WM.prototype.get;
    var wmSet = WM.prototype.set;
    var then = Promise.prototype.then;
    var slice = String.prototype.slice;
    var indexOf = String.prototype.indexOf;
    var isView = ArrayBuffer.isView;

    // --- the top-level page: a frame takes its page's level and key ----------------------
    var scheme = loc.protocol;
    var host = loc.hostname;
    var port = loc.port;
    if (W.top !== W) {
        var origin = null;
        try {
            var anc = loc.ancestorOrigins;
            if (anc && anc.length) {
                origin = anc[anc.length - 1];
            }
        } catch (e) {}
        if ((!origin || origin === "null") && document.referrer) {
            origin = document.referrer;
        }
        if (origin && origin !== "null") {
            try {
                var u = new URL(origin);
                scheme = u.protocol;
                host = u.hostname;
                port = u.port;
            } catch (e) {}
        }
    }
    scheme = apply(slice, scheme, [0, -1]);
    host = host.toLowerCase().replace(/\.$/, "");
    port = port ? +port : { http: 80, https: 443, ws: 80, wss: 443, ftp: 21 }[scheme] || 0;

    var level = C.d;
    for (var i = 0; i < C.r.length; i++) {
        var r = C.r[i];
        if (r[0] && r[0] !== scheme) {
            continue;
        }
        if (r[1] === 1 && host !== r[2]) {
            continue;
        }
        if (r[1] === 2 && host !== r[2] && !host.endsWith("." + r[2])) {
            continue;
        }
        if (r[3] && r[3] !== port) {
            continue;
        }
        level = r[4];
        break;
    }
    if (!level) {
        return;
    }
    var strict = level === 2;

    // The site (`ermine_core::fingerprint::site`): about the registrable domain.
    function siteOf(h) {
        if (h.indexOf(":") >= 0 || h.indexOf(".") < 0 || /^[0-9.]+$/.test(h)) {
            return h;
        }
        var priv = C.p.split(" ");
        for (var i = 0; i < priv.length; i++) {
            var sfx = "." + priv[i];
            if (h.length > sfx.length && h.endsWith(sfx)) {
                var rest = h.slice(0, h.length - sfx.length);
                return rest.slice(rest.lastIndexOf(".") + 1) + sfx;
            }
        }
        var l = h.split(".");
        var n = l.length;
        var keep = n >= 3 && l[n - 1].length === 2 && (" " + C.s + " ").indexOf(" " + l[n - 2] + " ") >= 0 ? 3 : 2;
        return l.slice(n - keep).join(".");
    }

    // --- the seed: the key and the site, hashed ---------------------------------------------
    function fmix(h) {
        h ^= h >>> 16;
        h = imul(h, 0x85ebca6b);
        h ^= h >>> 13;
        h = imul(h, 0xc2b2ae35);
        h ^= h >>> 16;
        return h >>> 0;
    }
    var site = siteOf(host);
    var h1 = C.k[0] ^ 0x9e3779b9;
    var h2 = C.k[1] ^ 0x85ebca6b;
    for (var j = 0; j < site.length; j++) {
        var ch = site.charCodeAt(j);
        h1 = fmix(h1 ^ ch ^ imul(j, 0x27d4eb2d));
        h2 = imul(h2 ^ ch, 0x01000193);
    }
    var seed = fmix(h1 ^ fmix(h2 ^ C.k[2]) ^ C.k[3]);
    C = null;
    function sub(n) {
        return fmix(seed ^ imul(n, 0x9e3779b1));
    }
    var S_CANVAS = sub(1);
    var S_GL = sub(2);
    var S_AUDIO = sub(3);

    // --- replacing functions -------------------------------------------------------------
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
    // `fn(origGetter, self)` replaces getter `name` of `obj`.
    function hookGet(obj, name, fn) {
        var d = obj && getDesc(obj, name);
        if (!d || typeof d.get !== "function") {
            return;
        }
        d.get = wrap(d.get, function (orig, self, args) {
            return fn(orig, self, args);
        });
        defProp(obj, name, d);
    }
    hook(Function.prototype, "toString", function (orig, self, args) {
        var s = apply(wmGet, natives, [self]);
        return s !== undefined ? s : apply(orig, self, args);
    });

    // --- pixels ----------------------------------------------------------------------------
    // Set the low bits of the colour channels of at most one opaque pixel in every 32x16
    // cell of canvas coordinates, the pixel and the bits chosen by the seed. Fixed cells
    // give every read of a region the same answer, however it is cut up; setting (not
    // flipping) the bits makes noise applied twice (two realms' replacements) the same as
    // once; a channel at 0, 1, 254 or 255 is left alone (pure colours stay pure). `d` holds
    // RGBA rows of `w` pixels from offset `o`, the region's corner at (`x0`, `y0`).
    function noisePixels(d, o, x0, y0, w, h, s) {
        if (w <= 0 || h <= 0) {
            return false;
        }
        var changed = false;
        var cx1 = floor((x0 + w - 1) / 32);
        var cy1 = floor((y0 + h - 1) / 16);
        for (var cy = floor(y0 / 16); cy <= cy1; cy++) {
            for (var cx = floor(x0 / 32); cx <= cx1; cx++) {
                var r = fmix(s ^ imul(cx, 0x9e3779b1) ^ imul(cy, 0x85ebca77));
                var px = cx * 32 + (r & 31);
                var py = cy * 16 + ((r >>> 5) & 15);
                if (px < x0 || py < y0 || px >= x0 + w || py >= y0 + h) {
                    continue;
                }
                var i = o + ((py - y0) * w + (px - x0)) * 4;
                if (d[i + 3] !== 255) {
                    continue;
                }
                for (var k = 0; k < 3; k++) {
                    var v = d[i + k];
                    if (v > 1 && v < 254) {
                        var nv = (v & 254) | ((r >>> (9 + k)) & 1);
                        if (nv !== v) {
                            d[i + k] = nv;
                            changed = true;
                        }
                    }
                }
            }
        }
        return changed;
    }

    var CanvasP = W.HTMLCanvasElement && HTMLCanvasElement.prototype;
    var OffP = W.OffscreenCanvas && OffscreenCanvas.prototype;
    var Ctx2dP = W.CanvasRenderingContext2D && CanvasRenderingContext2D.prototype;
    var OffCtxP = W.OffscreenCanvasRenderingContext2D && OffscreenCanvasRenderingContext2D.prototype;
    function getter(p, name) {
        var d = p && getDesc(p, name);
        return d && d.get;
    }
    function method(p, name) {
        var d = p && getDesc(p, name);
        return d && d.value;
    }
    var canvasW = getter(CanvasP, "width");
    var canvasH = getter(CanvasP, "height");
    var offW = getter(OffP, "width");
    var offH = getter(OffP, "height");
    var canvasGetContext = method(CanvasP, "getContext");
    var offGetContext = method(OffP, "getContext");
    var createElement = Document.prototype.createElement;
    var drawImage = method(Ctx2dP, "drawImage");
    var getImageData = method(Ctx2dP, "getImageData");
    var putImageData = method(Ctx2dP, "putImageData");
    var offDrawImage = method(OffCtxP, "drawImage");
    var offGetImageData = method(OffCtxP, "getImageData");
    var offPutImageData = method(OffCtxP, "putImageData");
    var ctxAttrs = method(Ctx2dP, "getContextAttributes");
    var imgData = getter(W.ImageData && ImageData.prototype, "data");
    var imgW = getter(W.ImageData && ImageData.prototype, "width");
    var imgH = getter(W.ImageData && ImageData.prototype, "height");
    var OffscreenCanvasC = W.OffscreenCanvas;

    // Canvases and their contexts, for the colour space of a copy (a canvas of another
    // realm, unknown here, is copied in sRGB).
    var contexts = new WM();
    var getProto = Object.getPrototypeOf;
    function recordContext(orig, self, args) {
        var ctx = apply(orig, self, args);
        if (ctx) {
            apply(wmSet, contexts, [self, ctx]);
            if (typeof args[0] === "string" && apply(indexOf, args[0], ["webgl"]) >= 0) {
                patchGL(getProto(ctx));
            }
        }
        return ctx;
    }
    hook(CanvasP, "getContext", recordContext);
    hook(OffP, "getContext", recordContext);

    // A copy of `canvas` with the noise in it, or null to read the canvas itself (nothing
    // to change, too big, tainted: the original then answers or throws). A canvas without
    // a context copies as transparent, which has no pixel to change; its context is not
    // asked for, which would create one.
    function noisyCopy(canvas, offscreen) {
        try {
            var ctx = apply(wmGet, contexts, [canvas]);
            var w = apply(offscreen ? offW : canvasW, canvas, []);
            var h = apply(offscreen ? offH : canvasH, canvas, []);
            if (!w || !h || w * h > 16777216) {
                return null;
            }
            var space = "srgb";
            try {
                if (ctx && ctxAttrs && ctx instanceof CanvasRenderingContext2D) {
                    space = apply(ctxAttrs, ctx, []).colorSpace || space;
                }
            } catch (e) {}
            var opts = { willReadFrequently: true, colorSpace: space };
            var copy;
            var c2;
            if (offscreen) {
                copy = new OffscreenCanvasC(w, h);
                c2 = apply(offGetContext, copy, ["2d", opts]);
                apply(offDrawImage, c2, [canvas, 0, 0]);
            } else {
                copy = apply(createElement, document, ["canvas"]);
                copy.width = w;
                copy.height = h;
                c2 = apply(canvasGetContext, copy, ["2d", opts]);
                apply(drawImage, c2, [canvas, 0, 0]);
            }
            var img = apply(offscreen ? offGetImageData : getImageData, c2, [0, 0, w, h]);
            if (!noisePixels(apply(imgData, img, []), 0, 0, 0, w, h, S_CANVAS)) {
                return null;
            }
            apply(offscreen ? offPutImageData : putImageData, c2, [img, 0, 0]);
            return copy;
        } catch (e) {
            return null;
        }
    }
    function fromCopy(offscreen) {
        return function (orig, self, args) {
            return apply(orig, noisyCopy(self, offscreen) || self, args);
        };
    }
    hook(CanvasP, "toDataURL", fromCopy(false));
    hook(CanvasP, "toBlob", fromCopy(false));
    hook(OffP, "convertToBlob", fromCopy(true));

    function readImage(orig, self, args) {
        var img = apply(orig, self, args);
        try {
            var data = apply(imgData, img, []);
            if (data instanceof Uint8ClampedArray) {
                var sx = args[0] | 0;
                var sy = args[1] | 0;
                if ((args[2] | 0) < 0) {
                    sx += args[2] | 0;
                }
                if ((args[3] | 0) < 0) {
                    sy += args[3] | 0;
                }
                noisePixels(data, 0, sx, sy, apply(imgW, img, []), apply(imgH, img, []), S_CANVAS);
            }
        } catch (e) {}
        return img;
    }
    hook(Ctx2dP, "getImageData", readImage);
    hook(OffCtxP, "getImageData", readImage);

    // --- WebGL ---------------------------------------------------------------------------------
    var RGBA = 0x1908;
    var UNSIGNED_BYTE = 0x1401;
    var UNMASKED_VENDOR = 0x9245;
    var UNMASKED_RENDERER = 0x9246;
    function readPixels(orig, self, args) {
        var res = apply(orig, self, args);
        try {
            var px = args[6];
            if (args[4] === RGBA && args[5] === UNSIGNED_BYTE && isView(px) && px.BYTES_PER_ELEMENT === 1) {
                var off = args.length > 7 ? args[7] >>> 0 : 0;
                noisePixels(px, off, args[0] | 0, args[1] | 0, args[2] | 0, args[3] | 0, S_GL);
            }
        } catch (e) {}
        return res;
    }
    // The renderer without the GPU's model: "ANGLE (Apple, ANGLE Metal Renderer: Apple M2
    // Pro, Unspecified Version)" is "ANGLE (Apple, ANGLE Metal Renderer, Unspecified
    // Version)". The vendor, the graphics API and a software renderer's name stay, which
    // is what sites choose code paths by.
    function renderer(v) {
        if (apply(indexOf, v, ["ANGLE ("]) !== 0) {
            return v;
        }
        var comma = apply(indexOf, v, [", "]);
        var vendor = comma > 0 ? apply(slice, v, [7, comma]) : "Unknown";
        var kinds = [
            [/SwiftShader/i, "SwiftShader Device"],
            [/llvmpipe/i, "llvmpipe"],
            [/Metal/, "ANGLE Metal Renderer"],
            [/Direct3D11|D3D11/, "Direct3D11"],
            [/Direct3D9|D3D9/, "Direct3D9"],
            [/Vulkan/, "Vulkan"],
            [/OpenGL ES/, "OpenGL ES"],
            [/OpenGL/, "OpenGL"],
        ];
        var kind = "Unknown";
        for (var i = 0; i < kinds.length; i++) {
            if (kinds[i][0].test(v)) {
                kind = kinds[i][1];
                break;
            }
        }
        return "ANGLE (" + vendor + ", " + kind + ", Unspecified Version)";
    }
    function getParameter(orig, self, args) {
        var v = apply(orig, self, args);
        if (typeof v === "string") {
            if (args[0] === UNMASKED_RENDERER) {
                return strict ? "ANGLE (Google, Generic Renderer, Unspecified Version)" : renderer(v);
            }
            if (args[0] === UNMASKED_VENDOR && strict) {
                return "Google Inc. (Google)";
            }
        }
        return v;
    }
    // WebGL's prototypes are patched when a page first makes a context: touching them
    // here would make Blink build both interfaces (hundreds of constants and methods) in
    // every document, about 1 ms, where few documents use WebGL. A context comes only from
    // `getContext`, whose replacement calls this.
    var patched = new WM();
    function patchGL(p) {
        if (!p || apply(wmGet, patched, [p])) {
            return;
        }
        apply(wmSet, patched, [p, true]);
        hook(p, "readPixels", readPixels);
        hook(p, "getParameter", getParameter);
    }

    // --- audio -----------------------------------------------------------------------------------
    // A sample is moved onto a grid of 1/q steps (2^-15 for samples, a 16-bit converter's
    // resolution, far below hearing) at an offset within the step (one of 128) chosen by
    // the seed and the sample's index. The differences between machines are much smaller
    // than a step, so they are gone; the offsets differ per site (with 4 of them, two
    // sites' sums over 500 samples matched one time in fifty). Done again it changes
    // nothing (the result is exact in a float: 16 bits of steps and 8 of offset), so every
    // realm and every read agrees.
    function grid(a, q) {
        var lim = 65536 / q;
        for (var i = 0; i < a.length; i++) {
            var x = a[i];
            if (x > -lim && x < lim) {
                a[i] = (floor(x * q) + ((fmix(S_AUDIO ^ imul(i, 0x9e3779b1)) & 127) * 2 + 1) / 256) / q;
            }
        }
    }
    var BufP = W.AudioBuffer && AudioBuffer.prototype;
    var getChannelData = method(BufP, "getChannelData");
    // AudioBuffer -> bit mask of the channels done here (only to skip the work again).
    var done = new WM();
    function gridChannel(buf, ch, data) {
        var mask = apply(wmGet, done, [buf]) | 0;
        if (ch < 31 && mask & (1 << ch)) {
            return;
        }
        grid(data, 32768);
        if (ch < 31) {
            apply(wmSet, done, [buf, mask | (1 << ch)]);
        }
    }
    hook(BufP, "getChannelData", function (orig, self, args) {
        var data = apply(orig, self, args);
        try {
            gridChannel(self, args[0] >>> 0, data);
        } catch (e) {}
        return data;
    });
    hook(BufP, "copyFromChannel", function (orig, self, args) {
        try {
            var ch = args[1] >>> 0;
            gridChannel(self, ch, apply(getChannelData, self, [ch]));
        } catch (e) {}
        return apply(orig, self, args);
    });
    var AnP = W.AnalyserNode && AnalyserNode.prototype;
    function gridFloats(q) {
        return function (orig, self, args) {
            var res = apply(orig, self, args);
            try {
                if (args[0] instanceof Float32Array) {
                    grid(args[0], q);
                }
            } catch (e) {}
            return res;
        };
    }
    function flipBytes(orig, self, args) {
        var res = apply(orig, self, args);
        try {
            var a = args[0];
            if (a instanceof Uint8Array) {
                for (var i = 0; i < a.length; i++) {
                    if ((fmix(S_AUDIO ^ i) & 15) === 0 && a[i] > 1 && a[i] < 254) {
                        a[i] ^= 1;
                    }
                }
            }
        } catch (e) {}
        return res;
    }
    // Decibels on a grid of 1/64 dB (to 1024 dB either way), samples as above.
    hook(AnP, "getFloatFrequencyData", gridFloats(64));
    hook(AnP, "getFloatTimeDomainData", gridFloats(32768));
    hook(AnP, "getByteFrequencyData", flipBytes);
    hook(AnP, "getByteTimeDomainData", flipBytes);

    // --- hardware and versions -----------------------------------------------------------------
    var NavP = W.Navigator && Navigator.prototype;
    // Cores: from half the real number (at least 2) to all of them, so a page's worker pool
    // still gets at least half the machine.
    hookGet(NavP, "hardwareConcurrency", function (orig, self, args) {
        var n = apply(orig, self, args);
        if (typeof n !== "number" || n <= 2) {
            return n;
        }
        var lo = Math.max(2, floor(n / 2));
        return lo + (sub(4) % (n - lo + 1));
    });
    // Memory (GB, Chromium's power of two): 4 or 8 where there is that much (Chrome said
    // at most 8 for years; 16 and 32 are rare), else the real value.
    hookGet(NavP, "deviceMemory", function (orig, self, args) {
        var m = apply(orig, self, args);
        if (typeof m !== "number" || m < 8) {
            return m;
        }
        return sub(5) & 1 ? 8 : 4;
    });
    function major(v) {
        var s = "" + v;
        var dot = apply(indexOf, s, ["."]);
        return dot < 0 ? s : apply(slice, s, [0, dot]);
    }
    function reduceUA(v) {
        if (!v || typeof v !== "object") {
            return v;
        }
        if (typeof v.uaFullVersion === "string") {
            v.uaFullVersion = major(v.uaFullVersion) + ".0.0.0";
        }
        var list = v.fullVersionList;
        if (list && typeof list.length === "number") {
            var out = [];
            for (var i = 0; i < list.length; i++) {
                out[i] = { brand: list[i].brand, version: major(list[i].version) + ".0.0.0" };
            }
            v.fullVersionList = out;
        }
        if (typeof v.platformVersion === "string" && v.platformVersion) {
            v.platformVersion = major(v.platformVersion) + ".0.0";
        }
        if (strict) {
            if ("architecture" in v) {
                v.architecture = "";
            }
            if ("bitness" in v) {
                v.bitness = "";
            }
            if ("wow64" in v) {
                v.wow64 = false;
            }
        }
        return v;
    }
    hook(W.NavigatorUAData && NavigatorUAData.prototype, "getHighEntropyValues", function (orig, self, args) {
        return apply(then, apply(orig, self, args), [reduceUA]);
    });

    if (!strict) {
        return;
    }

    // --- strict only ------------------------------------------------------------------------------
    // The screen is the window: its size, at the screen's corner, 24-bit colour.
    var outerW = getter(W, "outerWidth") || function () {
        return W.innerWidth;
    };
    var outerH = getter(W, "outerHeight") || function () {
        return W.innerHeight;
    };
    var ScreenP = W.Screen && Screen.prototype;
    function constant(v) {
        return function () {
            return v;
        };
    }
    function windowSize(get) {
        return function () {
            return apply(get, W, []);
        };
    }
    hookGet(ScreenP, "width", windowSize(outerW));
    hookGet(ScreenP, "height", windowSize(outerH));
    hookGet(ScreenP, "availWidth", windowSize(outerW));
    hookGet(ScreenP, "availHeight", windowSize(outerH));
    hookGet(ScreenP, "availLeft", constant(0));
    hookGet(ScreenP, "availTop", constant(0));
    hookGet(ScreenP, "colorDepth", constant(24));
    hookGet(ScreenP, "pixelDepth", constant(24));
    hookGet(ScreenP, "isExtended", constant(false));
    ["screenX", "screenY", "screenLeft", "screenTop"].forEach(function (name) {
        hookGet(W, name, constant(0));
    });
    // No battery level and charging state to tell visits apart.
    if (NavP && "getBattery" in NavP) {
        delete NavP.getBattery;
    }
    // Before a permission, one device per kind without ids (not how many cameras).
    hook(W.MediaDevices && MediaDevices.prototype, "enumerateDevices", function (orig, self, args) {
        return apply(then, apply(orig, self, args), [
            function (list) {
                for (var i = 0; i < list.length; i++) {
                    if (list[i].label) {
                        return list;
                    }
                }
                var seen = {};
                var out = [];
                for (var j = 0; j < list.length; j++) {
                    if (!seen[list[j].kind]) {
                        seen[list[j].kind] = true;
                        out.push(list[j]);
                    }
                }
                return out;
            },
        ]);
    });
})(/*CONFIG*/ null);
