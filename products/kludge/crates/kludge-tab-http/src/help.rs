//! The HTTP tab's key tables: one per pane, state, popup and form, the
//! only place its keys are written (`Tab::help_tables`). The `?` modal's
//! Here section, the reference sections, the chat's key reference and
//! `docs/guides/keys.md` are all derived from them.
//!
//! A row says what the key does, checked against its handler; a key is
//! written once per table. The request pane's sub-tab tables end with
//! the same three rows ([`REQ_NAV`], [`REQ_SAVE`], [`REQ_SEND`]) so the
//! Here section of any sub-tab says how to leave it and send.

use kludge_tab_api::{HelpTable, HereKey};

use crate::popup::{FormKind, PickKind, Popup};
use crate::profiles::{ProfFocus, SideView};
use crate::{EditTarget, HttpTab, Pane, Prompt, REQUEST_TABS};

/// Every HTTP table, in reference order: the keys of every area first,
/// then the sidebar, the URL bar and request pane, the response, and the
/// overlays, pickers, forms and prompts.
pub(crate) const HTTP_TABLES: &[&HelpTable] = &[
    &EVERY_AREA,
    &TREE,
    &TREE_FORM,
    &MOVE_PICKER,
    &IMPORT_PICKER,
    &EXPORT_PICKER,
    &COLL_VARS,
    &PROVIDERS,
    &PROVIDERS_FILTER,
    &FLOWS,
    &FLOWS_FILTER,
    &FLOW_TARGET_PICKER,
    &PROFILES_LIST,
    &PROFILES_GRID,
    &PROFILE_RAW,
    &COOKIES,
    &URL_BAR,
    &REQ_KV,
    &REQ_PRESET_ROW,
    &REQ_BODY,
    &REQ_AUTH,
    &REQ_SETTINGS,
    &REQ_SCRIPTS,
    &REQ_ASSERT,
    &REQ_VARS,
    &REQ_DOCS,
    &EDIT_FIELD,
    &EDIT_CELL,
    &EDIT_PART,
    &EDIT_NUMBER,
    &BODY_EDITOR,
    &SEND_AUTH_PICKER,
    &TOKEN_FORM,
    &ENTRIES,
    &FLOWS_ON_OPEN,
    &CURL_IMPORT,
    &RESPONSE,
    &RESPONSE_SEARCH,
    &JSON_FILTER,
    &RESPONSE_FORM,
    &DIFF_PICKER,
    &DIFF,
    &CODE_PICKER,
    &WEBSOCKET,
    &WEBSOCKET_INPUT,
    &HISTORY,
    &HISTORY_SEARCH,
    &RUNNER,
    &RUN_QUESTION,
    &FORM,
    &NAME_PROMPT,
    &CONFIRM,
];

// -- rows shared by several tables ----------------------------------------

/// The request pane's sub-tab and URL-bar moves (every sub-tab table).
const REQ_NAV: HereKey = (
    "h / l  Tab / S-Tab  H / L",
    "sub-tab",
    "Previous / next request sub-tab: Params, Headers, Body, Auth, Settings, Scripts, Assert, Vars, Docs; k at the top goes up to the URL bar",
);
/// `S` where a request is edited: what saving shares.
const REQ_SAVE: HereKey = (
    "S",
    "save",
    "Save the request (other windows follow a saved request; unsaved edits stay in this window)",
);
/// The sends of the URL bar and the request pane.
const REQ_SEND: HereKey = (
    "s / w / n",
    "send / with auth / entries",
    "Send the request; w: send it once with another auth (a picker: as saved, a token preset, a pasted token); n: the request's entries (send once with one, fill the tab, save the tab as one)",
);
/// A picker's moves (every one-list picker).
const PICK_MOVE: HereKey = ("j / k  g / G", "move", "Move through the rows");
/// A picker's choice.
const PICK_CHOOSE: HereKey = (
    "Enter / l / 1-9",
    "choose",
    "Take the row under the cursor; a digit takes that row at once",
);
/// A picker's cancel.
const PICK_CANCEL: HereKey = ("Esc / q", "cancel", "Close the picker, nothing done");
/// A compact form's moves.
const FORM_FIELD: HereKey = ("Tab / Down  S-Tab / Up", "field", "Next / previous field");
/// A compact form's text editing.
const FORM_TYPE: HereKey = (
    "type",
    "edit",
    "Type into the field (paste works); Left / Right / Home / End move, Backspace / Delete erase; on a choice or yes / no field, t / Left / Right change it (y / n set a yes / no)",
);
/// A compact form's cancel.
const FORM_CANCEL: HereKey = ("Esc", "cancel", "Close the form, nothing done");

// -- every area -----------------------------------------------------------

/// The keys every area answers unless the area binds the letter itself.
pub(crate) const EVERY_AREA: HelpTable = HelpTable {
    title: "HTTP - every area",
    here: "Here: every area",
    keys: &[
        (
            "] / [",
            "next / previous area",
            "Move between the areas: sidebar, request (URL bar and request pane), response; it wraps. Only these leave an area: arrows and h j k l move inside it",
        ),
        (
            "s",
            "send",
            "Send the request in front (the sidebar's providers rows save an entry instead)",
        ),
        (
            "S",
            "save",
            "Save the request in front (other windows follow a saved request; unsaved edits stay in this window)",
        ),
        (
            "gt / gT  } / {",
            "request tab",
            "Next / previous request tab: the strip above the URL bar, one tab per opened request (up to 12)",
        ),
        (
            "x",
            "close tab",
            "Close the request tab (y / n when it has unsaved edits, marked +); the last one resets to a blank request",
        ),
        ("A", "new collection", "A new collection (asks its name)"),
        (
            "I",
            "import curl",
            "Import the clipboard's curl: a form that makes it a flow (an entry) of the saved request it matches, or a new request. In the Collections tree: a picker of the clipboard's curl or a file or folder (Postman, Bruno, OpenAPI, Insomnia, HAR, curl); in the Profiles view: a .env file",
        ),
        (
            "'",
            "history",
            "The request history: every send, searchable, with its response",
        ),
        (
            "E",
            "profiles",
            "The sidebar's Profiles view (app profile, HTTP pin, vars)",
        ),
        (
            "v",
            "new profile",
            "A new profile, made this session's app profile (asks its name). Elsewhere v is the area's own: the tree's collection vars, Cookies' reveal, a GraphQL body's variables, the response body's selection",
        ),
        ("Y", "copy URL", "Copy the full URL"),
        (
            "yy / yh / yp / yq",
            "copy URL part",
            "Copy the full URL / its host / its path / its query (in the tree y yanks the request; in the response body y copies)",
        ),
        (
            "yc",
            "copy as curl",
            "Copy the request as a curl command ({{KEY}} and secrets resolved, inherited headers and auth, the profile's connection keys)",
        ),
        (
            "yC",
            "copy as code",
            "Copy the request as code: a picker of fetch (JavaScript), Python requests, HTTPie, Go net/http, Rust reqwest or hurl ({{KEY}} kept)",
        ),
        (
            "gr",
            "runner results",
            "The collection runner's results (the latest run; H / L older / newer)",
        ),
        (
            "Tab / S-Tab",
            "sub-tabs",
            "In the request or response pane: its sub-tabs. Elsewhere they switch kludge's tabs (<leader> N always does)",
        ),
        (
            "Esc",
            "stop / cancel",
            "Stop a streaming response from any area; in a field, prompt, form or picker: stop editing / cancel",
        ),
        (
            "paste a curl",
            "fill request",
            "A curl command pasted into the URL field fills the open request (nothing saved; I imports it instead)",
        ),
    ],
};

// -- the sidebar ----------------------------------------------------------

/// The Collections tree.
pub(crate) const TREE: HelpTable = HelpTable {
    title: "HTTP - Collections tree",
    here: "Here: Collections tree",
    keys: &[
        ("j / k  gg / G", "move", "Rows of the tree; top / bottom"),
        (
            "Enter",
            "open / run",
            "A request: open it in its request tab (focus that tab when it is open; a request with flows - executeFlow, previewWorkflow - asks which flow first); a collection or folder: run every request in it (y / n, o the run options)",
        ),
        (
            "l / o / Right",
            "open / fold",
            "A request: open it in its tab (with flows: asks which flow first); a collection or folder: fold or unfold it",
        ),
        (
            "h / Left",
            "fold / parent",
            "Fold the open collection or folder, else go to the row's parent",
        ),
        (
            "zR / zM / za",
            "open all / close all / fold",
            "Open / close every collection and folder; fold the row ([http] tree_start: how the tree starts)",
        ),
        (
            "n / N",
            "new request / folder",
            "A new blank request / a new folder in the cursor's folder (asks the name)",
        ),
        (
            "a",
            "save here",
            "Save the working request (the tab in front: URL, headers, body) as a new request in the cursor's folder (asks the name)",
        ),
        (
            "c",
            "clone",
            "Clone the request (asks the name, `<name> copy`)",
        ),
        ("r", "rename", "Rename the collection, folder or request"),
        (
            "m",
            "move",
            "Move the request to another folder or collection (a picker)",
        ),
        (
            "d",
            "delete",
            "Delete the collection, folder or request (y / n)",
        ),
        (
            "J / K",
            "reorder",
            "Move the request or folder down / up among its siblings",
        ),
        (
            "y / p",
            "yank / paste",
            "Yank the request; paste it at the cursor (into any collection)",
        ),
        (
            "I",
            "import",
            "Import a collection or a curl: a picker of the clipboard's curl (a flow when it matches a saved request) or a file or folder - Postman v2.1, Bruno, OpenAPI 3, Insomnia v4, HAR 1.2 or curl (link y / n keeps a Bruno folder in sync)",
        ),
        (
            "X",
            "export",
            "Export the collection: a picker of Bruno folder, Postman v2.1, OpenAPI 3 or hurl, then the path",
        ),
        (
            "e",
            "inherited settings",
            "A collection or folder: edit what its requests inherit - auth, headers, vars - as .bru text in the vim buffer (:w saves)",
        ),
        (
            "v",
            "collection vars",
            "The collection's vars in a grid under the tree (w saves, r reverts, h back)",
        ),
        ("w", "save vars", "Save the collection vars' unsaved edits"),
        (
            "R",
            "re-read",
            "Re-read a linked collection's folder (+added ~updated -removed)",
        ),
        (
            "C",
            "cookies",
            "The HTTP profile's cookie jar (the sidebar's Cookies view)",
        ),
        (
            "H / L",
            "views",
            "Previous / next sidebar view: Collections, Profiles, Cookies",
        ),
    ],
};

/// A tree form: clone, rename, a new request or folder, an import path.
pub(crate) const TREE_FORM: HelpTable = HelpTable {
    title: "HTTP - tree form (c / r / n / N / import path)",
    here: "Here: tree form",
    keys: &[
        FORM_TYPE,
        (
            "Enter",
            "submit",
            "Clone, rename, create or import with what is typed (a problem keeps the form open and says why)",
        ),
        FORM_FIELD,
        FORM_CANCEL,
    ],
};

/// `m`: where the request goes.
pub(crate) const MOVE_PICKER: HelpTable = HelpTable {
    title: "HTTP - move to (m)",
    here: "Here: move to",
    keys: &[
        PICK_MOVE,
        (
            "Enter",
            "move",
            "Move the request into the folder or collection under the cursor",
        ),
        PICK_CANCEL,
    ],
};

/// `I` in the tree.
pub(crate) const IMPORT_PICKER: HelpTable = HelpTable {
    title: "HTTP - import picker (I in the tree)",
    here: "Here: import",
    keys: &[
        (
            "1",
            "curl",
            "The clipboard's curl: the import form (a flow of the request it matches, or a new request)",
        ),
        (
            "2",
            "file or folder",
            "A path form: a Postman, Bruno, OpenAPI, Insomnia, HAR or curl file, or a Bruno folder",
        ),
        PICK_MOVE,
        PICK_CHOOSE,
        PICK_CANCEL,
    ],
};

/// `X` in the tree.
pub(crate) const EXPORT_PICKER: HelpTable = HelpTable {
    title: "HTTP - export format (X)",
    here: "Here: export format",
    keys: &[
        (
            "1-4",
            "format",
            "Bruno folder, Postman v2.1, OpenAPI 3 or hurl; then a form asks the path",
        ),
        PICK_MOVE,
        PICK_CHOOSE,
        PICK_CANCEL,
    ],
};

/// `v` in the tree: the collection's vars grid.
pub(crate) const COLL_VARS: HelpTable = HelpTable {
    title: "HTTP - collection vars (v)",
    here: "Here: collection vars",
    keys: &[
        (
            "j / k  gg / G",
            "move",
            "The collection's vars; PgUp / PgDn a page",
        ),
        (
            "Enter",
            "edit",
            "Edit the value (a hidden secret starts empty: Esc keeps it)",
        ),
        ("a", "add", "Add a var"),
        ("d", "delete", "Delete the var, or the V range (y confirms)"),
        (
            "y / p",
            "yank / paste",
            "Yank the real value; paste a value, or .env lines as new vars",
        ),
        (
            "V",
            "range",
            "Start / end a range (j / k extend it); Esc clears it",
        ),
        (
            "S / v",
            "secret / reveal",
            "Toggle secret; reveal / hide the value",
        ),
        (
            "zc / zo / za",
            "fold",
            "Close / open / toggle the section's fold",
        ),
        (
            "w / r",
            "save / revert",
            "Save the grid's edits into the collection / drop them",
        ),
        ("h / Left / Esc", "back", "Back to the tree"),
    ],
};

/// The providers block above the tree.
pub(crate) const PROVIDERS: HelpTable = HelpTable {
    title: "HTTP - providers",
    here: "Here: providers",
    keys: &[
        (
            "j / k  g / G",
            "move",
            "Rows of the providers list (the shown ones); k on the tree's first row comes up here, j past the last goes back",
        ),
        (
            "m / Enter",
            "list / fold",
            "On the providers head: list the providers from Valkey ([http.providers]), or collapse the list (the head then reads + providers)",
        ),
        (
            "Enter / l / o",
            "fill",
            "A provider: put its body into the runprovider request (the tab in front, another open tab, or the first in a collection) - its saved entry, else a sample from its schema; the tab is marked modified, nothing is saved",
        ),
        (
            "s",
            "save entry",
            "Save the runprovider request's current body (and its own security_context header, if it sets one) as this provider's entry: saved beside its name. Without one, security_context comes from [http.providers]",
        ),
        (
            "d",
            "delete entry",
            "Delete this provider's saved entry (y deletes, any other key keeps it)",
        ),
        (
            "/",
            "filter",
            "Narrow the provider rows (any case); Enter keeps the filter, Esc clears it",
        ),
        (
            "r / R",
            "list again",
            "Read the provider keys from Valkey (and the saved entries) again; the filter stays",
        ),
        ("Esc", "clear filter", "Clear a kept filter"),
        ("] / [", "area", "Leave the sidebar"),
    ],
};

/// The Flows block between the providers block and the tree (8.9).
pub(crate) const FLOWS: HelpTable = HelpTable {
    title: "HTTP - flows",
    here: "Here: flows",
    keys: &[
        (
            "j / k  g / G",
            "move",
            "Rows of the Flows block; k on the tree's first row comes up here, k on its head goes up to the providers, j past the last goes back to the tree",
        ),
        (
            "m / Enter",
            "fold",
            "On the flows row: fold or unfold the list of flows (every collection's)",
        ),
        (
            "Enter / l / o",
            "open",
            "A flow: open the request it fills with it applied - its vars as request vars, its body, its headers; the tab is marked modified, nothing is saved. Filling two (executeflow, previewWorkflow): asks which",
        ),
        (
            "d",
            "delete",
            "Delete the flow (y deletes, any other key keeps it)",
        ),
        (
            "a",
            "move into Flows",
            "Requests saved with a flow id typed in (executeFlow/<id>) become flows named after the id: a store backup first, each request deleted once its flow reads back (y asks first)",
        ),
        (
            "/",
            "filter",
            "Narrow the flow rows by name, collection or flow id (any case); the head reads (2 of 5); Enter keeps the filter, Esc clears it",
        ),
        (
            "r / R",
            "read again",
            "Read the flows from the store again; the filter stays",
        ),
        ("Esc", "clear filter", "Clear a kept filter"),
        ("] / [", "area", "Leave the sidebar"),
    ],
};

/// The Flows block's `/` filter being typed (8.14).
pub(crate) const FLOWS_FILTER: HelpTable = HelpTable {
    title: "HTTP - flows filter (/)",
    here: "Here: flows filter",
    keys: &[
        (
            "type",
            "narrow",
            "Narrow the flow rows by name, collection or flow id (any case); Backspace erases",
        ),
        (
            "Enter",
            "keep",
            "Keep the filter and give the keys back to the list",
        ),
        ("Esc", "clear", "Clear the filter"),
    ],
};

/// `Enter` on a flow that fills two requests: which one.
pub(crate) const FLOW_TARGET_PICKER: HelpTable = HelpTable {
    title: "HTTP - flow's request",
    here: "Here: flow's request",
    keys: &[
        ("j / k  g / G", "move", "The requests the flow fills"),
        (
            "Enter / l / 1-9",
            "open",
            "Open that request with the flow applied (the tab marked modified, nothing saved)",
        ),
        ("Esc / q", "cancel", "Close the picker, nothing opened"),
    ],
};

/// The providers' `/` filter being typed.
pub(crate) const PROVIDERS_FILTER: HelpTable = HelpTable {
    title: "HTTP - providers filter (/)",
    here: "Here: providers filter",
    keys: &[
        (
            "type",
            "narrow",
            "Narrow the provider rows (any case); Backspace erases",
        ),
        (
            "Enter",
            "keep",
            "Keep the filter and give the keys back to the list",
        ),
        ("Esc", "clear", "Clear the filter"),
    ],
};

/// The sidebar's Profiles list.
pub(crate) const PROFILES_LIST: HelpTable = HelpTable {
    title: "HTTP - Profiles list",
    here: "Here: Profiles list",
    keys: &[
        (
            "Enter",
            "app",
            "Make the profile under the cursor this session's app profile (@); the HTTP profile follows it unless pinned",
        ),
        (
            "s",
            "http-only",
            "Pin it as the HTTP profile only, for {{KEY}} and cookies in this tab (*); the app profile stays",
        ),
        (
            "=",
            "follow",
            "Un-pin: the HTTP profile follows the app profile again",
        ),
        ("n", "new", "A new profile (asks its name)"),
        ("l / Right", "edit", "Edit its vars in the grid below"),
        (
            "j / k  gg / G",
            "move",
            "The profiles (@ the app profile, * the HTTP pin)",
        ),
        (
            "w / r",
            "save / revert",
            "Save the profile's edits (history kept) / drop them",
        ),
        (
            "R",
            "raw",
            "The profile as raw .env text (# [http] / # [env]); :w parses and saves",
        ),
        (
            "I / E",
            "import / export",
            "Import a .env file into the profile / export its http, env or both parts",
        ),
        (
            "C / D",
            "clone / delete",
            "Clone the profile / delete it (history keeps it)",
        ),
        (
            "H / L",
            "views",
            "Previous / next sidebar view: Collections, Profiles, Cookies",
        ),
        ("Esc", "collections", "Back to the Collections view"),
    ],
};

/// The Profiles view's grid: the shared profile grid's keys, then the
/// tab's own.
pub(crate) const PROFILES_GRID: HelpTable = HelpTable {
    title: "HTTP - Profiles grid",
    here: "Here: Profiles grid",
    keys: kludge_tab_api::profile_grid_keys![
        (
            "w / r",
            "save / revert",
            "Save the grid's edits (history kept) / drop them",
        ),
        ("R", "raw", "Raw .env text (# [http] / # [env])"),
        (
            "h / Left / Esc",
            "list",
            "Back to the profile list (Esc clears a range first)",
        ),
    ],
};

/// `R`: the profile's raw `.env` text.
pub(crate) const PROFILE_RAW: HelpTable = HelpTable {
    title: "HTTP - profile raw .env (R)",
    here: "Here: profile raw .env",
    keys: &[
        (
            "vim keys",
            "edit",
            "A full vim buffer: both parts under # [http] / # [env] markers",
        ),
        (
            ":w / :wq",
            "save",
            "Parse and save (bad lines refused by their number) / and close",
        ),
        ("q / Esc / :q", "close", "Close when clean"),
        (":q!", "discard", "Close, dropping the edits"),
    ],
};

/// The sidebar's Cookies view (the HTTP profile's jar).
pub(crate) const COOKIES: HelpTable = HelpTable {
    title: "HTTP - Cookies",
    here: "Here: Cookies",
    keys: &[
        (
            "j / k  gg / G",
            "move",
            "The cookies, by domain, path and name",
        ),
        (
            "v",
            "reveal",
            "Show / mask the values (masked again when you leave)",
        ),
        (
            "e / Enter",
            "edit",
            "Edit the cookie: name, value, domain, path, expiry, secure, http only",
        ),
        ("n", "new", "Add a cookie to the jar"),
        ("d", "delete", "Delete the cookie under the cursor"),
        ("D", "clear domain", "Delete every cookie of its domain"),
        (
            "X",
            "clear jar",
            "Delete every cookie of the profile (y / n)",
        ),
        (
            "H / L",
            "views",
            "Previous / next sidebar view: Collections, Profiles, Cookies",
        ),
        ("Esc", "collections", "Back to the Collections view"),
    ],
};

// -- the URL bar and the request pane -------------------------------------

/// The URL bar (method + URL).
pub(crate) const URL_BAR: HelpTable = HelpTable {
    title: "HTTP - URL bar",
    here: "Here: URL bar",
    keys: &[
        (
            "e / Enter",
            "edit URL",
            "Edit the URL (on the method, Enter picks the next method)",
        ),
        (
            "h / l  Left / Right",
            "method / URL",
            "Focus the method / the URL",
        ),
        (
            "m / M",
            "method",
            "Next / previous method: GET, POST, PUT, PATCH, DELETE, HEAD, OPTIONS, WS (a WebSocket)",
        ),
        (
            "j / Down",
            "request pane",
            "Down to the request pane (k at its top comes back)",
        ),
        (
            "I",
            "import curl",
            "Import the clipboard's curl: a form that makes it a flow of the saved request it matches (a flow when it matches), or a new request",
        ),
        REQ_SAVE,
        REQ_SEND,
    ],
};

/// Params / Headers (and a Form body): a key / value table.
pub(crate) const REQ_KV: HelpTable = HelpTable {
    title: "HTTP - request Params / Headers",
    here: "Here: request Params / Headers",
    keys: &[
        ("j / k  gg / G", "row", "Move between the rows"),
        ("a", "add", "Add a row"),
        ("e / Enter", "edit", "Edit the cell under the column cursor"),
        (
            "Left / Right",
            "key / value",
            "The key / value column (past either one: the next sub-tab)",
        ),
        ("m", "toggle", "Turn the row on / off ([x])"),
        ("dd", "delete", "Delete the row"),
        (
            "dimmed rows",
            "inherited",
            "Headers from the folder or collection (from <folder>); a header of the same name here wins",
        ),
        REQ_NAV,
        REQ_SAVE,
        REQ_SEND,
    ],
};

/// The Headers sub-tab's token preset row (`k` above the first header).
pub(crate) const REQ_PRESET_ROW: HelpTable = HelpTable {
    title: "HTTP - Headers token preset row",
    here: "Here: token preset row",
    keys: &[
        (
            "t / Enter",
            "preset",
            "The request's token preset: off, then each preset of the profile",
        ),
        (
            "f",
            "token",
            "The preset's token: the cached one while it is good, else a new one",
        ),
        (
            "o",
            "clear",
            "Clear the cached tokens (o then f fetches a new one)",
        ),
        ("j / Down", "headers", "Down to the headers"),
        REQ_NAV,
        REQ_SAVE,
        REQ_SEND,
    ],
};

/// The Body sub-tab (every kind).
pub(crate) const REQ_BODY: HelpTable = HelpTable {
    title: "HTTP - request Body",
    here: "Here: request Body",
    keys: &[
        (
            "t / T",
            "kind",
            "Next / previous body kind: None, Raw, JSON, Form, Multipart, GraphQL",
        ),
        (
            "e / Enter",
            "edit",
            "Raw / JSON: edit the body in the vim buffer (highlighted by Content-Type); GraphQL: the query; Form / Multipart: the row's cell",
        ),
        (
            "c",
            "Content-Type",
            "Raw: edit the body's Content-Type; Multipart: the part's",
        ),
        ("q", "query", "GraphQL: edit the query"),
        ("v", "variables", "GraphQL: edit the variables (JSON)"),
        (
            "j / k  gg / G",
            "row",
            "Form / Multipart: move between the rows",
        ),
        (
            "a",
            "add",
            "Form / Multipart: add a row (a part opens on its name)",
        ),
        ("m", "toggle", "Form / Multipart: turn the row on / off"),
        ("dd", "delete", "Form / Multipart: delete the row"),
        (
            "f",
            "file / text",
            "Multipart: the part is a file path or text",
        ),
        REQ_NAV,
        REQ_SAVE,
        REQ_SEND,
    ],
};

/// The Auth sub-tab (every kind).
pub(crate) const REQ_AUTH: HelpTable = HelpTable {
    title: "HTTP - request Auth",
    here: "Here: request Auth",
    keys: &[
        (
            "t / T",
            "kind",
            "Next / previous auth: None, Inherit (the folder's, else the collection's), Bearer, Basic, API key, OAuth 2.0, Digest, NTLM, AWS SigV4",
        ),
        ("j / k", "field", "Move between the fields"),
        (
            "e / Enter",
            "edit",
            "Edit the field. On a choice row: API key's Header / Query, OAuth's grant, preset or PKCE",
        ),
        (
            "Left / Right",
            "preset",
            "OAuth 2.0, on the Preset token row: the previous / next token preset",
        ),
        (
            "f",
            "fetch token",
            "Fetch a token (OAuth 2.0, any grant); with a preset: its cached token while it is good, else a new one",
        ),
        (
            "o",
            "clear tokens",
            "Clear the stored access / refresh tokens and the preset's cached one (o then f fetches a new one)",
        ),
        (
            "gg",
            "auth URL",
            "OAuth 2.0 authorization code: build the auth URL and copy it (on the Grant row: the top)",
        ),
        REQ_NAV,
        REQ_SAVE,
        REQ_SEND,
    ],
};

/// The Settings sub-tab.
pub(crate) const REQ_SETTINGS: HelpTable = HelpTable {
    title: "HTTP - request Settings",
    here: "Here: request Settings",
    keys: &[
        ("j / k", "row", "Timeout, Follow redirects, Max redirects"),
        (
            "e / Enter",
            "edit",
            "Edit the timeout / the max redirects (digits); on Follow redirects: turn it on / off",
        ),
        ("t", "toggle", "On Follow redirects: turn it on / off"),
        (
            "profile keys",
            "override",
            "_timeout_ms _redirects _proxy _tls_verify, and _client_cert _client_key _ca_cert (mutual TLS, a private CA), in the profile's http part override these; the sub-tab shows what is in force",
        ),
        REQ_NAV,
        REQ_SAVE,
        REQ_SEND,
    ],
};

/// The Scripts sub-tab.
pub(crate) const REQ_SCRIPTS: HelpTable = HelpTable {
    title: "HTTP - request Scripts",
    here: "Here: request Scripts",
    keys: &[
        (
            "j / k",
            "block",
            "The pre-request, post-response and tests blocks",
        ),
        (
            "e / Enter",
            "edit",
            "Edit the block in the vim buffer (JavaScript or Python); node / python3 from $PATH run it, its output in the response's Logs",
        ),
        (
            "t",
            "language",
            "JavaScript / Python for the block (tests run in the post script's language)",
        ),
        REQ_NAV,
        REQ_SAVE,
        REQ_SEND,
    ],
};

/// The Assert sub-tab.
pub(crate) const REQ_ASSERT: HelpTable = HelpTable {
    title: "HTTP - request Assert",
    here: "Here: request Assert",
    keys: &[
        (
            "e / Enter",
            "edit checks",
            "Edit the request's assertions (checks) in the vim buffer, one per line - status == 200, time < 500ms, body.items[0].id exists, headers.x-id matches ^\\d+$ - and :wq applies them",
        ),
        REQ_NAV,
        REQ_SAVE,
        REQ_SEND,
    ],
};

/// The Vars sub-tab.
pub(crate) const REQ_VARS: HelpTable = HelpTable {
    title: "HTTP - request Vars",
    here: "Here: request Vars",
    keys: &[
        (
            "e / Enter",
            "edit vars",
            "Edit the request's vars in the vim buffer: vars:pre-request (they win over every profile and collection var) and vars:post-response (a res. path such as res.body.token, written into the HTTP profile)",
        ),
        REQ_NAV,
        REQ_SAVE,
        REQ_SEND,
    ],
};

/// The Docs sub-tab.
pub(crate) const REQ_DOCS: HelpTable = HelpTable {
    title: "HTTP - request Docs",
    here: "Here: request Docs",
    keys: &[
        (
            "e / Enter",
            "edit docs",
            "Edit the request's notes (markdown) in the vim buffer",
        ),
        REQ_NAV,
        REQ_SAVE,
        REQ_SEND,
    ],
};

/// A one-line field being edited (the URL, a Content-Type, an auth field).
pub(crate) const EDIT_FIELD: HelpTable = HelpTable {
    title: "HTTP - editing a field",
    here: "Here: editing a field",
    keys: &[
        (
            "type",
            "input",
            "Type into the field; paste works (a curl pasted into the URL fills the request)",
        ),
        ("Esc / Enter", "stop", "Stop editing (the text stays)"),
        ("Left / Right  Home / End", "move", "Move the cursor"),
        ("Backspace / Delete", "erase", "Erase a character"),
    ],
};

/// A key / value cell being edited.
pub(crate) const EDIT_CELL: HelpTable = HelpTable {
    title: "HTTP - editing a key / value cell",
    here: "Here: editing a cell",
    keys: &[
        ("type", "input", "Type into the cell; paste works"),
        (
            "Tab / S-Tab",
            "key / value",
            "Swap to the row's other cell (key <-> value)",
        ),
        ("Esc / Enter", "stop", "Stop editing (the text stays)"),
        ("Left / Right  Home / End", "move", "Move the cursor"),
        ("Backspace / Delete", "erase", "Erase a character"),
    ],
};

/// A multipart part's cell being edited.
pub(crate) const EDIT_PART: HelpTable = HelpTable {
    title: "HTTP - editing a multipart part",
    here: "Here: editing a part",
    keys: &[
        ("type", "input", "Type into the cell; paste works"),
        (
            "Tab / S-Tab",
            "column",
            "Next / previous column: name, value (text or file path), Content-Type",
        ),
        ("Esc / Enter", "stop", "Stop editing (the text stays)"),
        ("Backspace / Delete", "erase", "Erase a character"),
    ],
};

/// A Settings number being edited.
pub(crate) const EDIT_NUMBER: HelpTable = HelpTable {
    title: "HTTP - editing a number (Settings)",
    here: "Here: editing a number",
    keys: &[
        ("0-9", "digits", "Type the timeout (ms) / the max redirects"),
        ("Backspace", "erase", "Drop the last digit"),
        ("Esc / Enter", "stop", "Stop editing"),
    ],
};

/// The vim buffer over the request pane: a body, a GraphQL query or its
/// variables, a script, the checks, the vars, the docs, a collection's
/// or folder's inherited settings.
pub(crate) const BODY_EDITOR: HelpTable = HelpTable {
    title: "HTTP - body editor",
    here: "Here: body editor",
    keys: &[
        (
            "vim keys",
            "edit",
            "A full vim buffer, highlighted for what it holds (JSON, GraphQL, JavaScript, Python, .bru)",
        ),
        (
            ":w",
            "apply",
            "Write the text into the request (a JSON body that does not parse is still applied; the status says where)",
        ),
        (":wq / :x", "apply + close", "Write and close"),
        (
            "=",
            "format JSON",
            "Re-indent JSON at 2 spaces, key order kept (normal mode)",
        ),
        (
            "q / Esc / :q",
            "close",
            "Close when clean (dirty: it stays open and says so)",
        ),
        (":q!", "discard", "Close, dropping the edits"),
    ],
};

/// `w`: send once with another auth.
pub(crate) const SEND_AUTH_PICKER: HelpTable = HelpTable {
    title: "HTTP - send with auth (w)",
    here: "Here: send with auth",
    keys: &[
        (
            "1",
            "as saved",
            "Send with the request's own auth (what it is says on the row)",
        ),
        (
            "2-9",
            "preset / paste",
            "Send once with that token preset; the last row: paste a token (a masked form) - this send only, nothing saved",
        ),
        PICK_MOVE,
        PICK_CHOOSE,
        PICK_CANCEL,
    ],
};

/// `w` > paste a token.
pub(crate) const TOKEN_FORM: HelpTable = HelpTable {
    title: "HTTP - paste a token (w)",
    here: "Here: paste a token",
    keys: &[
        ("type / paste", "token", "The bearer token (masked)"),
        (
            "Enter",
            "send",
            "Send the request once with it (nothing saved)",
        ),
        ("Esc", "cancel", "Close the form, nothing sent"),
    ],
};

/// 8.9: the request opened from the tree has flows - which one.
pub(crate) const FLOWS_ON_OPEN: HelpTable = HelpTable {
    title: "HTTP - flows on open",
    here: "Here: which flow",
    keys: &[
        (
            "j / k  g / G",
            "move",
            "Rows: As saved, then each flow that applies to the request just opened",
        ),
        (
            "Enter / o",
            "apply",
            "Put the flow into the tab: its vars as request vars, its body, its headers; the tab is marked modified, nothing is saved. As saved: the request as it is",
        ),
        (
            "d",
            "delete",
            "Delete the flow under the cursor (y deletes, any other key keeps it)",
        ),
        (
            "/",
            "filter",
            "Narrow the rows by name or var (any case); Enter keeps the filter, Esc clears it",
        ),
        (
            "Esc / q",
            "as saved",
            "Close the picker: the request as saved (Esc clears a kept filter first)",
        ),
    ],
};

/// `n`: the request's entries.
pub(crate) const ENTRIES: HelpTable = HelpTable {
    title: "HTTP - entries (n)",
    here: "Here: entries",
    keys: &[
        (
            "j / k  g / G",
            "move",
            "Rows: As saved, then each entry (flow) that applies to this request",
        ),
        (
            "Enter",
            "send once",
            "Send the request with the entry under the cursor (its vars, body, headers) - this send only, the tab is not changed; As saved sends it as it is",
        ),
        (
            "o",
            "fill",
            "Fill the tab with the entry: its vars as request vars, its body, its headers; the tab is marked modified, nothing is saved (S saves)",
        ),
        (
            "s",
            "save as entry",
            "Save the open tab as an entry (asks a name): its request vars, its body when it differs from the saved request's, its headers that differ; Authorization / Cookie / Host / Content-Length are left out",
        ),
        (
            "d",
            "delete",
            "Delete the entry under the cursor (y deletes, any other key keeps it)",
        ),
        (
            "/",
            "filter",
            "Narrow the rows by name or var (any case); Enter keeps the filter, Esc clears it",
        ),
        (
            "Esc / q",
            "close",
            "Close the picker (Esc clears a kept filter first)",
        ),
    ],
};

/// `I`: the curl import form.
pub(crate) const CURL_IMPORT: HelpTable = HelpTable {
    title: "HTTP - import curl (I)",
    here: "Here: import curl",
    keys: &[
        (
            "t / Left / Right",
            "collection",
            "On the collection row: the next / previous collection; the verdict follows (a flow of a request, a new request, or the nearest request and why it does not match)",
        ),
        (
            "type",
            "name",
            "The flow's (entry's) name, or the new request's; it starts as the verdict's and follows it until you type",
        ),
        (
            "t / y / n",
            "replace",
            "On the replace row: overwrite a flow (or request) of that name",
        ),
        ("Tab / Up / Down", "field", "Next / previous field"),
        (
            "Enter",
            "import",
            "Save it: a flow (selected in the Flows block; Enter there opens it), or a new request opened in its tab; never an Authorization header",
        ),
        ("Esc", "cancel", "Close the form, nothing saved"),
    ],
};

// -- the response ---------------------------------------------------------

/// The response pane.
pub(crate) const RESPONSE: HelpTable = HelpTable {
    title: "HTTP - response",
    here: "Here: response",
    keys: &[
        (
            "Tab / S-Tab  H / L",
            "sub-tab",
            "Body, Headers, Cookies, Logs",
        ),
        (
            "h j k l  w b e  0 ^ $",
            "move",
            "vim motions over the body, read-only (W B E too; counts: 3j); Home / End the first / last line",
        ),
        (
            "gg G  { }  %  PgUp PgDn  zz",
            "jump",
            "Top / bottom, paragraphs, the matching bracket, a page, centre the line",
        ),
        (
            "za zo zc  zM zR",
            "fold",
            "Toggle / open / close the JSON fold here; close / open every fold",
        ),
        ("zh / zl", "scroll sideways", "Scroll the body left / right"),
        (
            "/ ?  n N",
            "search",
            "Search the whole body forward / backward (smart case, the count in the title); next / previous match",
        ),
        (
            "v / V  y",
            "select + copy",
            "Select characters / lines, y copies them (Esc clears); y + a motion copies that",
        ),
        (
            "yy",
            "copy line",
            "Copy the line (on a closed fold: the whole block)",
        ),
        ("Y", "copy body", "Copy the whole body"),
        (
            "yh / yc",
            "copy headers / curl",
            "Copy the response headers / the request as curl",
        ),
        (
            "yC",
            "copy as code",
            "Copy the request as code: a picker of fetch, Python requests, HTTPie, Go net/http, Rust reqwest or hurl",
        ),
        (
            "f",
            "full size",
            "The response over the whole tab (f / q / Esc back)",
        ),
        (
            ".",
            "JSON filter",
            "A JSON body: show the value at a path such as .data.items[0] (. or Esc: the whole body)",
        ),
        (
            "x",
            "extract",
            "A JSON body: save the value on the line as a profile var (a form: key, value, http / env part)",
        ),
        (
            "o",
            "open in Editor",
            "Open the body in the Editor tab as a scratch buffer",
        ),
        (
            "s",
            "save body",
            "Write the body to a new file (a path form)",
        ),
        (
            "+",
            "save example",
            "Save the response as a named example on its saved request",
        ),
        (
            "D",
            "diff",
            "Diff the response against another: a picker of this request's last 20 responses (history) and its examples",
        ),
        (
            "Esc",
            "stop / clear",
            "Stop a streaming (chunked / SSE) body, what arrived stays; else clear the selection, the search, then the JSON filter",
        ),
    ],
};

/// A `/` / `?` search being typed in the response body.
pub(crate) const RESPONSE_SEARCH: HelpTable = HelpTable {
    title: "HTTP - response search (/ ?)",
    here: "Here: response search",
    keys: &[
        (
            "type",
            "query",
            "The text to find (smart case); Backspace erases",
        ),
        (
            "Enter",
            "search",
            "Go to the next (/) or previous (?) match; n / N then step",
        ),
        ("Esc", "cancel", "Drop the query"),
    ],
};

/// The `.` JSON filter line being typed.
pub(crate) const JSON_FILTER: HelpTable = HelpTable {
    title: "HTTP - JSON filter (.)",
    here: "Here: JSON filter",
    keys: &[
        (
            "type",
            "path",
            "A path such as .data.items[0] or .name; Backspace erases",
        ),
        (
            "Enter",
            "filter",
            "Show only the value at the path (. alone: the whole body)",
        ),
        ("Esc", "cancel", "Close the line, the view unchanged"),
    ],
};

/// The response's forms: `s` save the body, `+` an example, `x` extract.
pub(crate) const RESPONSE_FORM: HelpTable = HelpTable {
    title: "HTTP - response form (s / + / x)",
    here: "Here: response form",
    keys: &[
        FORM_TYPE,
        (
            "Enter",
            "save",
            "Write the body to the path / save the example under the name / set the profile var",
        ),
        FORM_FIELD,
        FORM_CANCEL,
    ],
};

/// `D`: what to diff against.
pub(crate) const DIFF_PICKER: HelpTable = HelpTable {
    title: "HTTP - diff against (D)",
    here: "Here: diff against",
    keys: &[
        (
            "rows",
            "sources",
            "This request's last 20 responses from the history, newest first, then its saved examples",
        ),
        PICK_MOVE,
        PICK_CHOOSE,
        PICK_CANCEL,
    ],
};

/// The response diff.
pub(crate) const DIFF: HelpTable = HelpTable {
    title: "HTTP - response diff",
    here: "Here: response diff",
    keys: &[
        ("j / k  gg / G  PgUp PgDn", "move", "The diff's rows"),
        ("n / N", "hunk", "Next / previous hunk"),
        (
            "< / >",
            "source",
            "Diff against the previous / next response of the picker's list",
        ),
        ("D", "swap", "Swap the two sides"),
        ("f", "full size", "The diff over the whole tab"),
        ("q / Esc", "back", "Back to the response"),
    ],
};

/// `yC`: copy the request as code.
pub(crate) const CODE_PICKER: HelpTable = HelpTable {
    title: "HTTP - copy as code (yC)",
    here: "Here: copy as code",
    keys: &[
        (
            "1-6",
            "language",
            "fetch (JavaScript), Python requests, HTTPie, Go net/http, Rust reqwest, hurl; {{KEY}} resolved as a send would",
        ),
        PICK_MOVE,
        PICK_CHOOSE,
        PICK_CANCEL,
    ],
};

/// A WebSocket session in the response pane (method WS).
pub(crate) const WEBSOCKET: HelpTable = HelpTable {
    title: "HTTP - WebSocket (method WS)",
    here: "Here: WebSocket",
    keys: &[
        (
            "s",
            "connect",
            "With the method WS, send connects the socket; the response pane shows the messages",
        ),
        ("i", "type", "Type a message (while the socket is open)"),
        ("Esc", "close", "Close the socket and the WebSocket view"),
        ("] / [", "area", "Leave the response pane"),
    ],
};

/// A WebSocket message being typed.
pub(crate) const WEBSOCKET_INPUT: HelpTable = HelpTable {
    title: "HTTP - WebSocket message (i)",
    here: "Here: WebSocket message",
    keys: &[
        (
            "type",
            "message",
            "The message; Backspace erases, paste works. The tab's own letters s S x y Y v A E I ' ] [ } { act instead of being typed: paste text that holds them",
        ),
        ("Enter", "send", "Send the message"),
        ("Esc", "stop", "Stop typing (the socket stays open)"),
    ],
};

// -- history, runner ------------------------------------------------------

/// `'`: the history overlay.
pub(crate) const HISTORY: HelpTable = HelpTable {
    title: "HTTP - history (')",
    here: "Here: history",
    keys: &[
        ("j / k  g / G", "move", "The sends, newest first"),
        (
            "Enter / l",
            "load",
            "Load the request and its response into the request tab",
        ),
        (
            "/",
            "search",
            "Search method, URL, status, date, request, collection and the bodies (every word must match; filters as you type, Enter keeps it)",
        ),
        (
            "f",
            "collection",
            "Show one collection's sends; again for the next, then all",
        ),
        ("d", "delete", "Delete the entry"),
        (
            "X",
            "clear",
            "Clear the whole history (y clears, any other key keeps it)",
        ),
        (
            "Esc",
            "clear / close",
            "Clear the search and the collection filter, then close",
        ),
        ("q / '", "close", "Close the history"),
    ],
};

/// The history's `/` search being typed.
pub(crate) const HISTORY_SEARCH: HelpTable = HelpTable {
    title: "HTTP - history search (/)",
    here: "Here: history search",
    keys: &[
        (
            "type",
            "search",
            "Filter the sends as you type; Backspace erases",
        ),
        (
            "Enter",
            "keep",
            "Keep the search and give the keys back to the list",
        ),
        ("Esc", "cancel", "Drop what was typed (a kept search stays)"),
    ],
};

/// A collection / folder run's results.
pub(crate) const RUNNER: HelpTable = HelpTable {
    title: "HTTP - runner",
    here: "Here: runner results",
    keys: &[
        (
            "j / k  g / G",
            "move",
            "The steps of the run: pass when every check passed (no checks: a status below 400)",
        ),
        ("Enter", "open", "Open the step's request in its tab"),
        (
            "H / L",
            "older / newer",
            "The previous / next run (the last 20 are kept this session)",
        ),
        (
            "s",
            "save report",
            "Write the run as JUnit XML (.xml) or JSON (.json) (a path form)",
        ),
        (
            "Esc",
            "stop / close",
            "Stop a running run, else close the view",
        ),
        (
            "q",
            "close",
            "Close the view (a run keeps going; gr reopens it)",
        ),
    ],
};

/// `Enter` on a collection / folder: run it?
pub(crate) const RUN_QUESTION: HelpTable = HelpTable {
    title: "HTTP - run? (Enter on a collection or folder)",
    here: "Here: run?",
    keys: &[
        ("y", "run", "Run every request in it, in order, once"),
        (
            "o",
            "options",
            "Run options: iterations, a CSV / JSON data file ({{column}} vars per row), a delay, bail on the first failure",
        ),
        ("n / Esc", "cancel", "Do not run"),
    ],
};

// -- forms and prompts ----------------------------------------------------

/// The compact forms: a cookie, the run options, a report or export path.
pub(crate) const FORM: HelpTable = HelpTable {
    title: "HTTP - form (cookie, run options, report or export path)",
    here: "Here: form",
    keys: &[
        FORM_TYPE,
        (
            "Enter",
            "submit",
            "Save the cookie / run / write the report / export (a problem keeps the form open and says why)",
        ),
        FORM_FIELD,
        FORM_CANCEL,
    ],
};

/// The one-line name prompts: `A` a collection, `a` a request, `v` a
/// profile.
pub(crate) const NAME_PROMPT: HelpTable = HelpTable {
    title: "HTTP - name prompt (A / a / v)",
    here: "Here: name prompt",
    keys: &[
        (
            "type",
            "name",
            "The new collection's, request's or profile's name; Backspace erases, paste works",
        ),
        ("Enter", "create", "Create it"),
        ("Esc", "cancel", "Nothing created"),
    ],
};

/// A yes / no question.
pub(crate) const CONFIRM: HelpTable = HelpTable {
    title: "HTTP - confirm (d / x / X)",
    here: "Here: confirm",
    keys: &[
        (
            "y",
            "yes",
            "Delete the tree row / close the tab with its unsaved edits / clear the cookie jar / delete the provider's entry",
        ),
        (
            "n / Esc",
            "no",
            "Keep it (a provider entry's delete: any other key keeps it)",
        ),
    ],
};

impl HttpTab {
    /// The focused state's table, in the order `handle_key_inner` hands
    /// the keys out: a prompt, the providers filter, a popup, a tree form,
    /// the raw .env, the body editor, a response form, the runner, a
    /// field, the history, a response search, then the focused area.
    pub(crate) fn here_now(&self) -> &'static HelpTable {
        if let Some(p) = &self.prompt {
            return match p {
                Prompt::NewRequest(_) | Prompt::NewCollection(_) | Prompt::NewEnv(_) => {
                    &NAME_PROMPT
                }
                Prompt::Run(_) => &RUN_QUESTION,
                Prompt::TreeDelete(_)
                | Prompt::CloseTab
                | Prompt::ClearJar
                | Prompt::ProviderDelete(_)
                | Prompt::FlowDelete(..)
                | Prompt::FlowsAdopt(_) => &CONFIRM,
            };
        }
        if self.providers_typing() {
            return &PROVIDERS_FILTER;
        }
        if self.flows_typing() {
            return &FLOWS_FILTER;
        }
        if let Some(p) = &self.popup {
            return match p {
                Popup::Entries(p) if p.on_open => &FLOWS_ON_OPEN,
                Popup::Entries(_) => &ENTRIES,
                Popup::CurlImport(_) => &CURL_IMPORT,
                Popup::Form {
                    kind: FormKind::SendToken,
                    ..
                } => &TOKEN_FORM,
                Popup::Form { .. } => &FORM,
                Popup::Pick { kind, .. } => match kind {
                    PickKind::Diff(_) => &DIFF_PICKER,
                    PickKind::Codegen => &CODE_PICKER,
                    PickKind::Export(_) => &EXPORT_PICKER,
                    PickKind::SendAuth(_) => &SEND_AUTH_PICKER,
                    PickKind::Import(_) => &IMPORT_PICKER,
                    PickKind::FlowTarget { .. } => &FLOW_TARGET_PICKER,
                },
            };
        }
        if self.tree.picker.is_some() {
            return &MOVE_PICKER;
        }
        if self.tree.form.is_some() {
            return &TREE_FORM;
        }
        if self.prof_raw.is_some() {
            return &PROFILE_RAW;
        }
        if self.body_edit.is_some() {
            return &BODY_EDITOR;
        }
        if self.resp_form.is_some() {
            return &RESPONSE_FORM;
        }
        if self.runner.view.is_some() {
            return &RUNNER;
        }
        if let Some(t) = self.edit_target {
            return match t {
                EditTarget::KvCell { .. } => &EDIT_CELL,
                EditTarget::MultipartCell { .. } => &EDIT_PART,
                EditTarget::SettingsTimeout | EditTarget::SettingsMaxRedirects => &EDIT_NUMBER,
                _ => &EDIT_FIELD,
            };
        }
        if self.history_open {
            if self.hist.query.is_some() {
                return &HISTORY_SEARCH;
            }
            if self.hist.confirm_clear {
                return &CONFIRM;
            }
            return &HISTORY;
        }
        if self.resp_view.filter_input.is_some() {
            return &JSON_FILTER;
        }
        if self.resp_view.input.is_some() {
            return &RESPONSE_SEARCH;
        }
        match self.focused {
            Pane::Sidebar => match self.side_view {
                SideView::Cookies => &COOKIES,
                SideView::Profiles => match self.prof_focus {
                    ProfFocus::List => &PROFILES_LIST,
                    ProfFocus::Grid => &PROFILES_GRID,
                },
                SideView::Collections if self.providers.cursor.is_some() => &PROVIDERS,
                SideView::Collections if self.flows.cursor.is_some() => &FLOWS,
                SideView::Collections if self.coll_vars_focused() => &COLL_VARS,
                SideView::Collections => &TREE,
            },
            Pane::Url => &URL_BAR,
            Pane::Request => self.request_here(),
            Pane::Response => match &self.ws_session {
                Some(s) if s.editing => &WEBSOCKET_INPUT,
                Some(_) => &WEBSOCKET,
                None if self.resp_view.diff.is_some() => &DIFF,
                None => &RESPONSE,
            },
        }
    }

    /// The request pane's sub-tab table.
    fn request_here(&self) -> &'static HelpTable {
        match REQUEST_TABS[self.request_tab] {
            "Headers" if self.preset_row_focus && self.preset_row_visible() => &REQ_PRESET_ROW,
            "Params" | "Headers" => &REQ_KV,
            "Body" => &REQ_BODY,
            "Auth" => &REQ_AUTH,
            "Settings" => &REQ_SETTINGS,
            "Scripts" => &REQ_SCRIPTS,
            "Assert" => &REQ_ASSERT,
            "Vars" => &REQ_VARS,
            _ => &REQ_DOCS,
        }
    }
}
