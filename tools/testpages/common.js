// Shared by the test pages: an event log readable with `ermine-cli eval 'JSON.stringify(__log)'`
// and shown in #log, plus filler paragraphs with links so a page scrolls.
window.__log = [];
function log(what) {
    window.__log.push(what);
    const el = document.getElementById("log");
    if (el) {
        el.textContent = window.__log.join("\n");
    }
}
function filler(parent, n) {
    for (let i = 0; i < n; i++) {
        const p = document.createElement("p");
        p.innerHTML = "Paragraph " + i + " with <a href='#p" + i + "' id='p" + i + "'>anchor " + i +
            "</a>. Lorem ipsum dolor sit amet, consectetur adipiscing elit, sed do eiusmod tempor.";
        parent.appendChild(p);
    }
}
