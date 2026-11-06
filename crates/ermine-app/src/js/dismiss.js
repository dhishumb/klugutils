// An Escape that reached the page (normal or insert mode) and that the page left
// unhandled: no listener called preventDefault (`Shell::page_key_unhandled`; a <dialog>
// that closed on it still counts as unhandled). If a control on the page says it has a popup
// open (`aria-expanded="true"`, which tippy.js sets on an interactive tippy's trigger, as
// ARIA menu buttons and comboboxes do), the popup is closed the way a mouse user closes
// it: a press on the page outside it. Jenkins's tippy.js dropdowns (a job's or build's
// menu, a breadcrumb's, "Add build step") have no Escape handling at all, in any browser;
// tippy hides on a mousedown outside, Jenkins on a click outside. The events go to
// <body> (outside every popup, nothing to activate), synthetic (untrusted), and the focus
// stays where it was. Runs in Ermine's world; the events reach the page's listeners.
// Returns how many controls were expanded (null: none, nothing sent).
(function () {
    var open = Array.prototype.filter.call(
        document.querySelectorAll('[aria-expanded="true"]'),
        function (el) { return el.getClientRects().length > 0; });
    var target = document.body || document.documentElement;
    if (!open.length || !target) {
        return null;
    }
    var at = {
        bubbles: true, cancelable: true, composed: true, view: window,
        clientX: 0, clientY: 0, screenX: 0, screenY: 0, button: 0,
    };
    var pointer = { pointerId: 1, pointerType: "mouse", isPrimary: true };
    function send(Type, type, extra) {
        target.dispatchEvent(new Type(type, Object.assign({}, at, extra)));
    }
    send(PointerEvent, "pointerdown", Object.assign({ buttons: 1 }, pointer));
    send(MouseEvent, "mousedown", { buttons: 1 });
    send(PointerEvent, "pointerup", Object.assign({ buttons: 0 }, pointer));
    send(MouseEvent, "mouseup", { buttons: 0 });
    send(MouseEvent, "click", { buttons: 0 });
    return open.length;
})()
