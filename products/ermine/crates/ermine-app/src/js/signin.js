// Ermine's fake sign-in check, page side (`content.safety.signin`). In a document with a
// sign-in field, after load and when such a field gets focus, it notes the signs of
// Microsoft's sign-in page and reports two or more to the browser process as
// `__ermine:KEY:signin:NAMES URL`; the shell decides (ermine_core::safety::signin) from
// those and the host. Nothing runs in a document without a sign-in field. In Ermine's
// world (`shell/world.rs`), with `insert.js`: the page can neither see it nor report.
(function () {
    if (window.__ermine_signin) {
        return;
    }
    window.__ermine_signin = true;
    var sent = false;
    var CDN = /^https:\/\/(aadcdn\.msftauth\.net|aadcdn\.msauth\.net|logincdn\.msftauth\.net|aadcdn\.msftauthimages\.net|aadcdn\.msauthimages\.net)\//;
    function check() {
        var d = document;
        if (sent || !d.querySelector("input[type=password],input[type=email],input[name=loginfmt]")) {
            return;
        }
        var s = [];
        if (/^\s*(sign in to your account|sign in to outlook|sign in to your microsoft account|microsoft account|sign in - microsoft)/i.test(d.title)) {
            s.push("title");
        }
        if (d.querySelector("#i0116,#i0118,#idSIButton9,input[name=loginfmt]")) {
            s.push("markup");
        }
        if (d.querySelector("img[src*='microsoft_logo' i],img[src*='bannerlogo' i],img.logo[alt='Microsoft' i]")) {
            s.push("logo");
        }
        var cdn = d.querySelector("[src*='aadcdn.msftauth.net'],[href*='aadcdn.msftauth.net'],[src*='aadcdn.msauth.net'],[href*='aadcdn.msauth.net'],[src*='logincdn.msftauth.net'],[href*='logincdn.msftauth.net']");
        if (!cdn && window.performance && performance.getEntriesByType) {
            var r = performance.getEntriesByType("resource");
            for (var i = 0; i < r.length && !cdn; i++) {
                cdn = CDN.test(r[i].name);
            }
        }
        if (cdn) {
            s.push("cdn");
        }
        if (s.length >= 2) {
            sent = true;
            console.log("__ermine:signin:" + s.join(",") + " " + location.href);
        }
    }
    window.addEventListener("load", function () { setTimeout(check, 0); });
    document.addEventListener("focusin", function (e) {
        if (!sent && e.target && e.target.tagName === "INPUT") {
            check();
        }
    }, true);
})();
