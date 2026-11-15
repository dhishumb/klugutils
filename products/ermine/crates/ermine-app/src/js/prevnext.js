// `navigate prev` / `navigate next` (qutebrowser's navigate.py `_find_prevnext`): the
// href of the page's previous or next link, or null. A `<link>` or `<a>` with
// rel=prev/previous (rel=next), or an `<a class="nav-prev">` (Hugo), wins; otherwise the
// first link whose text matches one of `hints.prev_regexes` / `hints.next_regexes`, tried
// in order (case-insensitive, as qutebrowser compiles them). The shell calls it as
// `(this file)(prev, regexes)`.
(function (prev, regexes) {
    const rels = prev ? ["prev", "previous"] : ["next"];
    const cls = prev ? "nav-prev" : "nav-next";
    const elems = Array.from(
        document.querySelectorAll('a[href], area[href], link[href], [role="link"][href]'));
    const words = (s) => (s || "").toLowerCase().split(/\s+/).filter(Boolean);
    const href = (e) => e.href || new URL(e.getAttribute("href"), document.baseURI).href;
    for (const e of elems) {
        const tag = e.tagName.toLowerCase();
        if (tag !== "link" && tag !== "a") continue;
        if (words(e.getAttribute("rel")).some((r) => rels.includes(r))) return href(e);
        if (e.classList && e.classList.contains(cls)) return href(e);
    }
    const links = elems.filter((e) => e.tagName.toLowerCase() !== "link");
    for (const source of regexes) {
        let re;
        try {
            re = new RegExp(source, "i");
        } catch (_) {
            continue;
        }
        for (const e of links) {
            const text = (e.textContent || "").trim();
            if (text && re.test(text)) return href(e);
        }
    }
    return null;
})
