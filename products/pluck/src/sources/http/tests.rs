//! HTTP (3.18.0) against the fake `kludge` (no process is started): the
//! tests of Kludge's HTTP menu before 3.18.0, at HTTP's own levels, and
//! the new ones (the formatted body, Providers, Edit and send).

use std::path::Path;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use crate::sources::cli::CONFIRM;

use crate::app::Row;
use crate::sources::kludge::tests::*;
use crate::sources::kludge::*;
use crate::sources::{Action, Body, Detail, Source, SourceId, Span, Tone};

use super::form;

#[test]
fn http_is_its_own_entry_with_its_levels_and_its_own_profile() {
    let (mut k, _) = fake_http();
    assert_eq!(k.id(), SourceId::Http);
    assert_eq!(k.name(), "HTTP");
    settle(&mut k, &[], "", |k| k.active.is_some());
    assert_eq!(
        texts(&k.rows_at(&[], 0, "")),
        [
            "Profile: local",
            "Collections",
            "Token presets",
            "History",
            "Providers",
            "Flows",
            "Import curl",
            "Import file…",
            "Import from a link…",
            "Export a collection…",
            "Help"
        ]
    );
    assert_eq!(k.rows_at(&[], 0, "").len(), super::TOP_ROWS);
    assert_eq!(k.crumbs(&[]), ["HTTP (local)"]);
    // Its own profile: picked here, it is HTTP's (`Action::Http`).
    settle(&mut k, &[0], "", |k| !loading(k, &[0]));
    let p = k.rows_at(&[0], 0, "");
    assert_eq!(
        k.activate(&p[2]),
        Action::Http(Op::SetProfile("dev".into()))
    );
    assert!(
        hint_of(&k.rows_at(&[], 0, "")[0]).contains("Kludge's active"),
        "{:?}",
        hint_of(&k.rows_at(&[], 0, "")[0])
    );
    k.set_profile("dev");
    assert!(hint_of(&k.rows_at(&[], 0, "")[0]).contains("config http_profile"));
    // Help: Pluck's keys for HTTP, then what Kludge prints.
    let help = k.rows_at(&[], 0, "").remove(10);
    let Action::Detail(id) = k.activate(&help) else {
        panic!("Help opens a detail")
    };
    k.open_detail(id, &waker());
    let d = loaded(&mut k, id);
    let Body::Text { text, .. } = &d.body else {
        panic!("{:?}", d.body)
    };
    assert!(text.starts_with("HTTP in Pluck (3.18.0)"), "{text}");
    assert!(text.contains("Ctrl+j: copy it pretty"));
    assert!(text.ends_with("kludge http - help"), "{text}");
    // Kludge's own tree: 3.22.0 drops HTTP's old place (it was for one
    // release, 3.18.0).
    let (mut kl, _) = fake();
    settle(&mut kl, &[], "", |k| k.active.is_some());
    let top = kl.rows_at(&[], 0, "");
    assert!(
        texts(&top).iter().all(|t| !t.is_empty() && t != "HTTP"),
        "{:?}",
        texts(&top)
    );
}

#[test]
fn http_loads_on_first_visit_then_nests() {
    let (mut k, f) = fake_http();
    let w = waker();
    k.visit(&[1], "", &w);
    assert!(loading(&k, &[1]), "a dim loading row first");
    settle(&mut k, &[1], "", |k| !loading(k, &[1]));
    assert_eq!(
        texts(&k.rows_at(&[1], 0, "")),
        [
            "cfaas-aws (REAL AWS - costs money - the AWS step only)",
            "cfaas-local (no AWS)",
            "MyTestCollection",
        ]
    );
    // The count on Collections: its requests (11).
    let top = k.rows_at(&[], 0, "");
    assert!(matches!(&top[1], Row::Node { tag, child: Some(1), .. } if tag == "11"));
    // The root's search lists the requests, tagged from their collection.
    let hits = k.rows(0, "ping");
    assert!(!hits.is_empty());
    assert!(
        hits.iter()
            .all(|r| matches!(r, Row::Node { source: SourceId::Http, tag, .. } if tag.starts_with("cfaas-local") || tag.starts_with("MyTest"))),
        "{hits:?}"
    );
    assert_eq!(
        texts(&k.rows_at(&[1, 1], 0, "")),
        ["agentcore-addition", "bedrock-sim-addition"]
    );
    assert_eq!(texts(&k.rows_at(&[1, 1, 0], 0, ""))[0], "GET ping");
    assert_eq!(
        k.crumbs(&[1, 1, 0]),
        [
            "HTTP (local)",
            "Collections",
            "cfaas-local (no AWS)",
            "agentcore-addition"
        ]
    );
    // Search at a middle level: that subtree's leaves, with their path.
    let hits = k.rows_at(&[1, 1], 0, "PING");
    let tags: Vec<String> = hits
        .iter()
        .map(|r| match r {
            Row::Node { text, tag, .. } => format!("{text} | {tag}"),
            _ => unreachable!(),
        })
        .collect();
    assert_eq!(
        tags,
        [
            "GET ping | agentcore-addition",
            "GET ping | bedrock-sim-addition"
        ]
    );
    // One `http ls`, however often the level is visited.
    let ls = f
        .calls
        .lock()
        .unwrap()
        .iter()
        .filter(|c| c.len() >= 2 && c[..2] == ["http", "ls"])
        .count();
    assert_eq!(ls, 1);
}

/// Before Kludge 7.3.0 (here: a version the fake does not give); from
/// 7.3.0 Enter opens Edit and send (3.30.0).
#[test]
fn before_7_3_enter_on_a_request_shows_http_show_and_ctrl_enter_sends_in_a_run() {
    let (mut k, _) = fake_http();
    settle(&mut k, &[1], "", |k| !loading(k, &[1]));
    let row = k.rows_at(&[1, 1, 0], 0, "").remove(0);
    let Action::Detail(id) = k.activate(&row) else {
        panic!("a request opens its detail")
    };
    k.open_detail(id, &waker());
    let t = Instant::now();
    while k.detail(id).unwrap().body == Body::Loading && t.elapsed() < Duration::from_secs(2) {
        k.visit(&[1, 1, 0], "", &waker());
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        k.detail(id).unwrap(),
        Detail {
            title: "GET ping".into(),
            body: Body::Text {
                text: "GET cfaas-local (no AWS)/agentcore-addition/ping".into(),
                truncated: false
            }
        }
    );
    // Ctrl+Enter sends in the panel's run view, never a terminal.
    assert_eq!(k.ctrl_enter(id), Some(Op::Run(id as usize)));
}

#[test]
fn tokens_are_the_presets_and_enter_fetches_into_a_masked_token_view() {
    let (mut k, f) = fake_http();
    settle(&mut k, &[], "", |k| k.active.is_some());
    settle(&mut k, &[2], "", |k| !loading(k, &[2]));
    let rows = k.rows_at(&[2], 0, "");
    assert_eq!(
        texts(&rows),
        ["Fetch all", "Okta (client credentials)", "Auth0 dev"]
    );
    let hint = |rows: &[Row], i: usize| match &rows[i] {
        Row::Node { hint, .. } => hint.clone(),
        _ => unreachable!(),
    };
    assert!(hint(&rows, 2).starts_with("no token cached · password · dev.auth0.test"));
    assert!(
        !calls(&f)
            .iter()
            .any(|c| c.len() >= 2 && c[..2] == ["http", "show"]),
        "no per-request scan"
    );
    let Action::Http(Op::Run(n)) = k.activate(&rows[2]) else {
        panic!("Enter fetches")
    };
    let id = k.start_run(n, &waker()).unwrap();
    let d = finished(&mut k, id);
    assert_eq!(d.title, "token: Auth0 dev");
    let secret: Vec<&Span> = spans(&d).iter().filter(|s| s.secret).collect();
    assert_eq!(secret.len(), 1);
    assert_eq!(secret[0].text, "fake-preset-token-0000-wxyz");
    let text = shown(&d);
    assert!(text.contains("token    ••••••••wxyz"), "{text}");
    assert!(text.contains("source   fetched"), "{text}");
    assert!(!text.contains("fake-preset"), "masked: {text}");
    assert!(calls(&f).contains(&vec![
        "http".into(),
        "token".into(),
        "--preset".into(),
        "AUTH0_DEV".into(),
        "--json".into()
    ]));
    // The row's hint now knows the fetched token's expiry.
    let rows = k.rows_at(&[2], 0, "");
    assert!(hint(&rows, 2).starts_with("expire"), "{}", hint(&rows, 2));
    // Closing the view drops the token.
    k.close_detail(id);
    let d = k.detail(id).unwrap();
    assert!(spans(&d).iter().all(|s| !s.secret));
    assert!(shown(&d).contains("dropped when its view closed"));
}

#[test]
fn a_send_shows_the_headers_then_the_json_body_formatted_and_masked() {
    let (mut k, f) = fake_http();
    settle(&mut k, &[1], "", |k| !loading(k, &[1]));
    let row = k.rows_at(&[1, 1, 0], 0, "").remove(0);
    let Row::Node { id: n, .. } = row else {
        unreachable!()
    };
    let Some(Op::Run(n)) = k.ctrl_enter(n) else {
        panic!()
    };
    let id = k.start_run(n, &waker()).unwrap();
    let d = finished(&mut k, id);
    assert_eq!(d.title, "kludge http send GET ping");
    assert!(
        calls(&f).contains(&args(&[
            "http",
            "send",
            "cfaas-local (no AWS)/agentcore-addition/ping",
            "-i",
            "--json",
            "--profile",
            "local"
        ])) || calls(&f).contains(&args(&[
            "http",
            "send",
            "cfaas-local (no AWS)/agentcore-addition/ping",
            "-i",
            "--json"
        ])),
        "{:?}",
        calls(&f)
    );
    let secrets: Vec<&str> = spans(&d)
        .iter()
        .filter(|s| s.secret)
        .map(|s| s.text.as_str())
        .collect();
    assert_eq!(
        secrets,
        [
            "sid=fake-cookie-value-5678; Path=/",
            "fake-api-key-abcd",
            "fake-not-a-real-token-1234"
        ]
    );
    // The status line, a header a line, then the body pretty, 2 spaces,
    // keys in their order; Kludge's stderr status line not twice.
    let text = shown(&d);
    assert_eq!(
        text,
        "HTTP 200 OK  12 ms  120 B\n\
         server: BaseHTTP/0.6 Python/3.13.5\n\
         content-type: application/json\n\
         set-cookie: ••••••••th=/\n\
         x-api-key: ••••••••abcd\n\
         content-length: 120\n\
         \n\
         {\n  \"status\": \"Healthy\",\n  \"access_token\": \"••••••••1234\",\n  \"count\": 3,\n  \
         \"ok\": true,\n  \"none\": null,\n  \"items\": [\n    1,\n    2.50\n  ]\n}\n"
    );
    // Each piece its colour.
    let tone = |t: &str| spans(&d).iter().find(|s| s.text == t).map(|s| s.tone);
    assert_eq!(tone("\"status\""), Some(Tone::Key));
    assert_eq!(tone("\"Healthy\""), Some(Tone::Str));
    assert_eq!(tone("3"), Some(Tone::Num));
    assert_eq!(tone("null"), Some(Tone::Lit));
    assert_eq!(tone("{"), Some(Tone::Punct));
    // Ctrl+c copies the body as it came; Ctrl+j its pretty form. Both
    // real, and kept out of the history (secrets were masked).
    let f = k.formatted(id).unwrap();
    assert_eq!(
        f.raw,
        serde_json::from_str::<serde_json::Value>(SEND_JSON).unwrap()["body"]
    );
    assert!(
        f.pretty
            .as_deref()
            .unwrap()
            .contains("\"access_token\": \"fake-not-a-real-token-1234\"")
    );
    assert!(f.secret);
    assert!(
        k.detail_keys(id)
            .contains(&"Ctrl+j copy pretty".to_string())
    );
    assert!(
        k.detail_keys(id)
            .contains(&"Ctrl+Shift+Enter edit and send".to_string())
    );
    // Leaving keeps the run: its row's tag and Ctrl+o bring it back.
    k.close_detail(id);
    let row = k.rows_at(&[1, 1, 0], 0, "").remove(0);
    assert!(matches!(&row, Row::Node { tag, .. } if tag.starts_with("exit 0 · ")));
    assert_eq!(k.ctrl_o(n as u64), Some(Op::LastRun(n)));
    assert!(k.keys(&row).contains(&"Ctrl+o last send".to_string()));
}

#[test]
fn http_show_reveals_by_running_again_and_forgets_it_on_close() {
    let (mut k, f) = fake_http();
    settle(&mut k, &[1], "", |k| !loading(k, &[1]));
    let row = k.rows_at(&[1, 1, 0], 0, "").remove(0);
    let Action::Detail(id) = k.activate(&row) else {
        panic!()
    };
    k.open_detail(id, &waker());
    assert!(k.can_reveal(id));
    k.reveal(id, true, &waker());
    let t = Instant::now();
    while k.detail(id).unwrap().body == Body::Loading && t.elapsed() < Duration::from_secs(2) {
        k.receive();
        std::thread::sleep(Duration::from_millis(5));
    }
    let d = k.detail(id).unwrap();
    assert_eq!(d.title, "GET ping (revealed)");
    assert!(matches!(&d.body, Body::Text { text, .. } if text.ends_with("with secrets")));
    assert!(
        calls(&f)
            .iter()
            .any(|c| c.contains(&"--reveal".to_string()))
    );
    k.close_detail(id);
    assert!(!k.details.contains_key(&(REVEAL_ID | id)));
    let d = k.detail(id).unwrap();
    assert_eq!(d.title, "GET ping");
}

/// Live, against the installed `kludge` (no AWS: Tokens only
/// ask it whether it knows the verb; the send goes to the localhost ping
/// request, which needs a server on 127.0.0.1:8080).
/// `cargo test kludge_live -- --ignored --nocapture`.
#[test]
#[ignore]
fn kludge_live_tokens_login_and_a_localhost_send() {
    if std::env::var_os("PLUCK_LIVE_REAL_TOOLS").is_none() {
        eprintln!("skipped: drives the user's real tools; set PLUCK_LIVE_REAL_TOOLS=1 to run it");
        return;
    }
    let bin = detect().expect("kludge installed");
    let mut k = crate::sources::http::new(bin);
    settle(&mut k, &[], "", |k| k.active.is_some());
    settle(&mut k, &[1], "", |k| !loading(k, &[1]));
    settle(&mut k, &[2], "", |k| !loading(k, &[2]));
    let tokens = texts(&k.rows_at(&[2], 0, ""));
    eprintln!("Tokens: {tokens:?}");
    // The ping: HTTP › Collections › cfaas-local › agentcore-addition ›
    // GET ping.
    let http = texts(&k.rows_at(&[1], 0, ""));
    let local = http
        .iter()
        .position(|t| t.starts_with("cfaas-local"))
        .unwrap();
    assert!(http[local].contains("no AWS"));
    let ping = k.rows_at(&[1, local, 0], 0, "").remove(0);
    let Row::Node { id: n, text, .. } = &ping else {
        unreachable!()
    };
    assert_eq!(text, "GET ping");
    let Some(Op::Run(n)) = k.ctrl_enter(*n) else {
        panic!()
    };
    let id = k.start_run(n, &waker()).unwrap();
    let d = finished(&mut k, id);
    eprintln!("Send: {:?}\n{}", d.body_state(), shown(&d));
}

#[test]
fn the_import_curl_row_opens_the_form_with_the_clipboard_curl_and_a_preview() {
    let (mut k, f) = fake_http();
    settle(&mut k, &[1], "", |k| !loading(k, &[1]));
    k.set_clipboard_curl(Some(ORDER_CURL.into()));
    let row = k.rows_at(&[], 0, "").remove(6);
    assert_eq!(texts(std::slice::from_ref(&row)), ["Import curl"]);
    assert_eq!(
        hint_of(&row),
        "from the clipboard: POST https://api.example.test/v1/orders?…"
    );
    assert_eq!(k.activate(&row), Action::Http(Op::ImportForm));
    assert_eq!(k.ctrl_enter(id_of(&row)), Some(Op::ImportForm));
    assert_eq!(k.keys(&row), ["Enter fill in and import"]);
    open_form(&mut k, None, "");
    assert_eq!(
        k.import_support(),
        Some(form::Support::Newer { replace: true })
    );
    let form = k.form().unwrap();
    assert_eq!(form.curl, ORDER_CURL, "the clipboard's newest curl");
    let form::Preview::Ready(p) = &form.preview else {
        panic!("{:?}", form.preview)
    };
    assert_eq!(
        (p.method.as_str(), p.name.as_str()),
        ("POST", "POST /v1/login")
    );
    assert!(p.headers[0].masked && p.query[1].masked);
    assert_eq!(form.name, "POST /v1/login", "the preview's name");
    assert!(!form.name_typed);
    // The dry run had the command on stdin, never on the command line.
    let inputs = f.inputs.lock().unwrap().clone();
    assert_eq!(
        inputs[0],
        (
            args(&["http", "import", "--curl", "-", "--dry-run", "--json"]),
            ORDER_CURL.to_string()
        )
    );
    assert!(
        calls(&f)
            .iter()
            .flatten()
            .all(|a| !a.contains("fake-token"))
    );
    // A command typed later is previewed once typing pauses; Kludge's
    // message stands in for a preview of something that is not curl.
    k.form_mut().unwrap().curl = "wget https://x".into();
    let t = Instant::now();
    while !matches!(k.form().unwrap().preview, form::Preview::Failed(_))
        && t.elapsed() < Duration::from_secs(2)
    {
        k.drive_form(&waker());
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        k.form().unwrap().preview,
        form::Preview::Failed("http import: --curl: the command starts with `curl`".into())
    );
    // A name of one's own is kept when the preview comes back.
    let fm = k.form_mut().unwrap();
    fm.name = "mine".into();
    fm.edited(form::Field::Name);
    fm.curl = ORDER_CURL.into();
    let t = Instant::now();
    while !matches!(k.form().unwrap().preview, form::Preview::Ready(_))
        && t.elapsed() < Duration::from_secs(2)
    {
        k.drive_form(&waker());
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(k.form().unwrap().name, "mine");
    k.close_form();
    assert!(k.form().is_none(), "the command goes with the form");
}

#[test]
fn the_form_suggests_collections_and_their_folders_and_says_what_is_new() {
    let (mut k, _) = fake_http();
    open_form(&mut k, Some(ORDER_CURL), "");
    use form::Field::{Collection, Folder};
    assert_eq!(
        k.suggestions(Collection),
        [
            "cfaas-aws (REAL AWS - costs money - the AWS step only)",
            "cfaas-local (no AWS)",
            "MyTestCollection"
        ]
    );
    k.form_mut().unwrap().collection = "LOCAL".into();
    assert_eq!(k.suggestions(Collection), ["cfaas-local (no AWS)"]);
    assert!(k.is_new(Collection), "LOCAL is not a collection yet");
    k.form_mut().unwrap().collection = "cfaas-local (no AWS)".into();
    assert!(!k.is_new(Collection));
    assert!(k.suggestions(Collection).is_empty(), "not the name itself");
    assert_eq!(
        k.suggestions(Folder),
        ["agentcore-addition", "bedrock-sim-addition"]
    );
    k.form_mut().unwrap().folder = "bed".into();
    assert_eq!(k.suggestions(Folder), ["bedrock-sim-addition"]);
    assert!(k.is_new(Folder));
    assert_eq!(form::clean_folder(" a / b/ "), "a/b");
    let many: Vec<String> = (0..9).map(|i| format!("c{i}")).collect();
    assert_eq!(form::filter(&many, "").len(), form::SUGGESTIONS);
    assert_eq!(
        form::filter(&["xab".into(), "abc".into()], "ab"),
        ["abc", "xab"]
    );
}

#[test]
fn the_form_imports_where_it_says_and_the_panel_finds_the_new_request() {
    let (mut k, f) = fake_http();
    open_form(&mut k, Some(ORDER_CURL), "Orders");
    // A collection is required, so nothing lands in `curl` by accident.
    k.form_mut().unwrap().collection.clear();
    assert_eq!(k.submit_form(&waker()), Err(form::Field::Collection));
    assert_eq!(
        k.form().unwrap().refusal(About::Collection),
        Some("name the collection it goes in")
    );
    assert!(form_imports(&f).is_empty(), "nothing ran");
    let fm = k.form_mut().unwrap();
    fm.collection = "Orders".into();
    fm.folder = "/v1/admin/".into();
    fm.name = "create order".into();
    fm.edited(form::Field::Name);
    assert_eq!(k.submit_form(&waker()), Ok(()));
    assert!(k.form().unwrap().importing());
    let imp = imported_soon(&mut k).expect("imported");
    assert_eq!(imp.path, "Orders/v1/admin/create order");
    assert_eq!(
        form_imports(&f),
        [(
            args(&[
                "http",
                "import",
                "--curl",
                "-",
                "--collection",
                "Orders",
                "--folder",
                "v1/admin",
                "--name",
                "create order",
                "--json"
            ]),
            ORDER_CURL.to_string()
        )]
    );
    // HTTP is listed again, and the new request is found by its path.
    let before = http_ls_count(&f);
    k.jump_to(imp.path.clone());
    let (path, row) = jump_soon(&mut k).expect("the jump");
    assert_eq!(http_ls_count(&f), before + 1, "HTTP listed again");
    // (The first crumb names the profile once `profile list` is back.)
    assert_eq!(
        k.crumbs(&path)[1..],
        ["Collections", "Orders", "v1", "admin"]
    );
    let rows = k.rows_at(&path, 0, "");
    assert_eq!(
        texts(std::slice::from_ref(&rows[row])),
        ["POST create order"]
    );
    // A path that is not there opens HTTP.
    k.jump_to("Nowhere/x".into());
    assert_eq!(jump_soon(&mut k), Some((vec![1], 0)));
}

#[test]
fn a_taken_name_is_said_under_the_name_and_ctrl_enter_again_replaces_it() {
    let (mut k, f) = fake_http();
    open_form(&mut k, Some(ORDER_CURL), "Orders");
    let fm = k.form_mut().unwrap();
    fm.name = "taken".into();
    fm.edited(form::Field::Name);
    k.submit_form(&waker()).unwrap();
    assert!(imported_soon(&mut k).is_none());
    let form = k.form().unwrap();
    assert_eq!(
        form.refusal(About::Name),
        Some(
            "http import: request `POST /v1/items` already exists in shop/orders/new (--replace overwrites it)"
        )
    );
    assert!(form.offers_replace());
    // Editing the name drops the offer.
    let fm = k.form_mut().unwrap();
    fm.name = "taken!".into();
    fm.edited(form::Field::Name);
    assert!(!k.form().unwrap().offers_replace());
    assert!(k.form().unwrap().refusal(About::Name).is_none());
    let fm = k.form_mut().unwrap();
    fm.name = "taken".into();
    k.submit_form(&waker()).unwrap();
    assert!(imported_soon(&mut k).is_none());
    assert!(k.form().unwrap().offers_replace());
    k.submit_form(&waker()).unwrap();
    let imp = imported_soon(&mut k).expect("replaced");
    assert_eq!(imp.name, "taken");
    let last = form_imports(&f).pop().unwrap().0;
    assert_eq!(last.last().map(String::as_str), Some("--replace"));
}

/// Kludge 6.4.0 matches a collection ignoring case, and refuses a `/` in
/// one and an empty folder part (exit 2): the form says so first, under
/// the field, and calls nothing.
#[test]
fn a_collection_in_other_case_is_reused_and_bad_names_are_said_before_kludge() {
    let (mut k, f) = fake_http();
    open_form(&mut k, Some(ORDER_CURL), "MYTESTCOLLECTION");
    use form::Field::{Collection, Folder};
    assert!(!k.is_new(Collection), "MyTestCollection, in other case");
    assert!(k.suggestions(Collection).is_empty(), "not itself again");
    k.submit_form(&waker()).unwrap();
    let imp = imported_soon(&mut k).expect("imported");
    assert_eq!(imp.collection, "MyTestCollection");
    assert!(!imp.created_collection);
    // A `/` in the collection, an empty folder part: refused here.
    let before = form_imports(&f).len();
    k.form_mut().unwrap().collection = "a/b".into();
    assert_eq!(k.submit_form(&waker()), Err(Collection));
    assert_eq!(
        k.form().unwrap().refusal(About::Collection),
        Some("`a/b`: a collection name has no /")
    );
    let fm = k.form_mut().unwrap();
    fm.collection = "shop".into();
    fm.folder = "orders//new".into();
    assert_eq!(k.submit_form(&waker()), Err(Folder));
    assert_eq!(
        k.form().unwrap().refusal(About::Folder),
        Some("`orders//new`: an empty folder name")
    );
    assert_eq!(form_imports(&f).len(), before, "Kludge was not asked");
    // Outer slashes and spaces are fine (Kludge trims them too).
    assert_eq!(form::folder_problem(" /orders/new/ "), None);
    assert_eq!(form::folder_problem(""), None);
    assert_eq!(form::clean_folder(" /Orders / new/ "), "Orders/new");
    assert!(form::same_name("Shop", "shop"));
}

#[test]
fn an_older_kludge_offers_only_the_curl_collection_and_still_jumps_to_the_request() {
    let (mut k, f) = fake_http();
    f.old_import.store(true, Ordering::Relaxed);
    open_form(&mut k, Some("curl http://127.0.0.1:8080/ping"), "Orders");
    assert_eq!(k.import_support(), Some(form::Support::Older));
    assert_eq!(
        k.form().unwrap().preview,
        form::Preview::Local("GET http://127.0.0.1:8080/ping".into()),
        "Pluck's own reading: no dry run"
    );
    k.submit_form(&waker()).unwrap();
    let imp = imported_soon(&mut k).expect("imported");
    assert_eq!(
        (imp.collection.as_str(), imp.path.as_str()),
        ("curl", "curl/GET /ping")
    );
    assert_eq!(
        form_imports(&f),
        [(
            args(&["http", "import", "--curl", "-"]),
            "curl http://127.0.0.1:8080/ping".to_string()
        )]
    );
    assert!(
        calls(&f)
            .iter()
            .all(|c| !c.contains(&"--dry-run".to_string())),
        "an older Kludge gets no dry run"
    );
    // The name with a `/` is one row under `curl`, not a folder `GET `.
    k.jump_to(imp.path);
    let (path, row) = jump_soon(&mut k).expect("the jump");
    assert_eq!(k.crumbs(&path)[1..], ["Collections", "curl"]);
    assert_eq!(texts(&k.rows_at(&path, 0, ""))[row], "GET /ping");
}

/// 3.11.0's bug: an import's reload asked for while a listing was on its
/// way (begun before the import) was lost, and the listing showed HTTP
/// without the new collection. Now that answer is dropped and HTTP lists
/// again.
#[test]
fn a_reload_asked_for_while_http_lists_lists_it_again() {
    let (mut k, f) = fake_http();
    let w = waker();
    k.visit(&[1], "", &w);
    assert!(loading(&k, &[1]), "the listing is on its way");
    k.reload_http();
    settle(&mut k, &[1], "", |k| !loading(k, &[1]));
    assert_eq!(
        http_ls_count(&f),
        2,
        "the older answer dropped, HTTP listed again"
    );
    // A file import's end reloads it too, as before.
    let before = http_ls_count(&f);
    k.reload_http();
    settle(&mut k, &[1], "", |k| !loading(k, &[1]));
    assert_eq!(http_ls_count(&f), before + 1);
}

#[test]
fn import_file_offers_recent_collections_filters_and_imports_or_links() {
    let (mut k, f) = fake_http();
    let home = scratch_home("import");
    k.home = Some(home.clone());
    settle(&mut k, &[1], "", |k| !loading(k, &[1]));
    let level = [7];
    assert_eq!(
        k.crumbs(&level).last().map(String::as_str),
        Some("Import file…")
    );
    settle(&mut k, &level, "", |k| k.rows_at(&level, 0, "").len() == 2);
    let rows = k.rows_at(&level, 0, "");
    let mut names = texts(&rows);
    names.sort();
    assert_eq!(names, ["bruno-col/", "postman.json"]);
    let bruno = rows
        .iter()
        .find(|r| texts(std::slice::from_ref(r))[0] == "bruno-col/")
        .unwrap();
    assert!(
        hint_of(bruno).starts_with("Bruno folder · ~/Desktop · "),
        "{}",
        hint_of(bruno)
    );
    // Typed text filters; a typed path gets a row of its own, first.
    assert_eq!(texts(&k.rows_at(&level, 0, "POST")), ["postman.json"]);
    k.visit(&level, "~/Downloads/postman.json", &waker());
    let rows = k.rows_at(&level, 0, "~/Downloads/postman.json");
    assert_eq!(
        texts(&rows),
        ["Import ~/Downloads/postman.json", "postman.json"]
    );
    assert_eq!(hint_of(&rows[0]), "Enter imports it");
    let Action::Http(Op::Run(n)) = k.activate(&rows[0]) else {
        panic!("Enter imports")
    };
    let id = k.start_run(n, &waker()).unwrap();
    let d = finished(&mut k, id);
    assert_eq!(d.title, "kludge http import ~/Downloads/postman.json");
    let path = home
        .join("Downloads/postman.json")
        .to_string_lossy()
        .into_owned();
    assert!(calls(&f).contains(&vec!["http".into(), "import".into(), path]));
    assert_eq!(
        status_soon(&mut k).as_deref(),
        Some("imported Fake Postman (2) (Postman v2.1): 2 request(s), 1 folder(s)")
    );
    // HTTP lists again (the level shows loading meanwhile).
    settle(&mut k, &level, "bruno", |k| {
        texts(&k.rows_at(&level, 0, "bruno")) == ["bruno-col/"]
    });
    // A Bruno folder: Ctrl+Enter keeps it linked.
    let bruno = k
        .rows_at(&level, 0, "bruno")
        .into_iter()
        .next()
        .expect("the Bruno folder");
    assert!(
        k.keys(&bruno)
            .contains(&"Ctrl+Enter import linked (--link)".to_string())
    );
    let Some(Op::Link(n)) = k.ctrl_enter(id_of(&bruno)) else {
        panic!("Ctrl+Enter links")
    };
    let id = k.start_linked(n, &waker()).unwrap();
    finished(&mut k, id);
    let dir = home
        .join("Desktop/bruno-col")
        .to_string_lossy()
        .into_owned();
    assert!(calls(&f).contains(&vec!["http".into(), "import".into(), dir, "--link".into()]));
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn a_refused_import_shows_kludges_message_not_its_report() {
    let (mut k, _) = fake_http();
    let n = k.insert(Built::leaf(
        "random.json",
        "",
        Item::ImportPath {
            path: "/x/random.json".into(),
            bruno: false,
        },
    ));
    let id = k.start_run(n, &waker()).unwrap();
    let d = finished(&mut k, id);
    assert_eq!(
        shown(&d),
        "http import --curl: the command starts with `curl`\n"
    );
    assert_eq!(
        status_soon(&mut k).as_deref(),
        Some(
            "kludge http import /x/random.json: http import --curl: the command starts with `curl`"
        )
    );
}

#[test]
fn ctrl_enter_runs_a_collection_or_folder_with_the_profile_as_env() {
    let (mut k, f) = fake_http();
    settle(&mut k, &[1], "", |k| !loading(k, &[1]));
    let local = k.rows_at(&[1], 0, "").remove(1);
    assert!(k.keys(&local).contains(&"Ctrl+Enter run".to_string()));
    let Some(Op::Run(n)) = k.ctrl_enter(id_of(&local)) else {
        panic!("Ctrl+Enter on a collection runs it")
    };
    let id = k.start_run(n, &waker()).unwrap();
    let d = finished(&mut k, id);
    assert_eq!(d.title, "kludge http run cfaas-local (no AWS)");
    assert!(shown(&d).contains("PASS  GET     ping"), "{}", shown(&d));
    assert!(calls(&f).contains(&vec![
        "http".into(),
        "run".into(),
        "cfaas-local (no AWS)".into()
    ]));
    assert_eq!(
        status_soon(&mut k).as_deref(),
        Some("run Fake Postman: 1 passed, 1 failed | 4 ms")
    );
    // The collection's tag says how its run went; Ctrl+o shows it.
    let local = k.rows_at(&[1], 0, "").remove(1);
    assert!(matches!(&local, Row::Node { tag, .. } if tag.starts_with("exit 0")));
    assert!(k.keys(&local).contains(&"Ctrl+o last run".to_string()));
    // A folder, with a profile chosen in Pluck: `--env`, not `--profile`.
    k.set_profile("dev");
    settle(&mut k, &[1], "", |k| !loading(k, &[1]));
    let folder = k.rows_at(&[1, 1], 0, "").remove(0);
    let Some(Op::Run(n)) = k.ctrl_enter(id_of(&folder)) else {
        panic!()
    };
    let id = k.start_run(n, &waker()).unwrap();
    finished(&mut k, id);
    assert!(calls(&f).contains(&vec![
        "http".into(),
        "run".into(),
        "cfaas-local (no AWS)/agentcore-addition".into(),
        "--env".into(),
        "dev".into()
    ]));
}

#[test]
fn real_aws_runs_and_sends_start_only_on_a_second_press_within_3_s() {
    let (mut k, f) = fake_http();
    settle(&mut k, &[1], "", |k| !loading(k, &[1]));
    let aws = k.rows_at(&[1], 0, "").remove(0);
    assert!(texts(std::slice::from_ref(&aws))[0].contains("REAL AWS"));
    assert!(
        k.keys(&aws)
            .contains(&"Ctrl+Enter run (twice: costs money)".to_string())
    );
    let Some(Op::Run(n)) = k.ctrl_enter(id_of(&aws)) else {
        panic!()
    };
    let ran = |f: &Fake| {
        calls(f)
            .iter()
            .any(|c| c.len() > 2 && c[..2] == ["http", "run"] && c[2].contains("REAL AWS"))
    };
    assert_eq!(
        k.start_run(n, &waker()),
        None,
        "the first press only arms it"
    );
    assert_eq!(k.take_status().as_deref(), Some(COSTS_MONEY));
    std::thread::sleep(Duration::from_millis(30));
    assert!(!ran(&f));
    // Too late: it arms again instead.
    let what = k.armed.what().unwrap().to_string();
    k.armed
        .arm_at(what, Instant::now() - CONFIRM - Duration::from_millis(1));
    assert_eq!(k.start_run(n, &waker()), None);
    let id = k
        .start_run(n, &waker())
        .expect("the second press within 3 s runs it");
    finished(&mut k, id);
    assert!(ran(&f));
    // A send inside it: the same.
    let req = k.rows_at(&[1, 0, 0], 0, "").remove(0);
    assert!(
        k.keys(&req)
            .contains(&"Ctrl+Enter send (twice: costs money)".to_string())
    );
    let Some(Op::Run(n)) = k.ctrl_enter(id_of(&req)) else {
        panic!()
    };
    assert_eq!(k.start_run(n, &waker()), None);
    assert!(
        !calls(&f)
            .iter()
            .any(|c| c.len() >= 2 && c[..2] == ["http", "send"])
    );
    // Another row's press in between disarms it.
    let local = k.rows_at(&[1, 1, 0], 0, "").remove(0);
    let Some(Op::Run(other)) = k.ctrl_enter(id_of(&local)) else {
        panic!()
    };
    let id = k.start_run(other, &waker()).expect("no AWS: runs at once");
    finished(&mut k, id);
    assert_eq!(k.start_run(n, &waker()), None, "armed afresh");
    let sends: Vec<Vec<String>> = calls(&f)
        .into_iter()
        .filter(|c| c.len() >= 2 && c[..2] == ["http", "send"])
        .collect();
    assert_eq!(sends.len(), 1);
    assert!(sends[0][2].starts_with("cfaas-local"));
}

/// Live (3.11.0), a SCRATCH store only (as above): the Import curl form
/// against the installed Kludge, with or without a scratch server
/// (`XDG_RUNTIME_DIR` short, in the scratch dir: never the real one).
/// 6.4.0 and newer: a dry run; a named import into a new collection and
/// folder; the same collection in other case reused; a taken name, then
/// `--replace`; a name with `/` one row; each found by the jump. Older:
/// the import into `curl` and its jump. Prints names, paths and yes/no
/// answers, never the command or a value.
#[test]
#[ignore]
fn kludge_live_scratch_import_form() {
    let db = std::env::var("KLUDGE_DB_PATH").expect("KLUDGE_DB_PATH: a scratch store");
    let home = std::env::var("HOME").unwrap();
    assert!(
        db.starts_with(&home) && Path::new(&home).parent() != Some(Path::new("/Users")),
        "a scratch HOME and store only"
    );
    let bin = detect().expect("kludge installed");
    let mut k = crate::sources::http::new(bin);
    settle(&mut k, &[], "", |k| k.active.is_some());
    let cmd = "curl -X POST 'https://h.test/v1/login?page=2&api_key=fake-key-1111' \
        -H 'Authorization: Bearer fake-token-0000' -H 'Content-Type: application/json' \
        -d '{\"user\":\"me\",\"password\":\"fake-pass-2222\"}'";
    let t = Instant::now();
    open_form(&mut k, Some(cmd), "");
    eprintln!(
        "support: {:?}, collections: {:?} ({} ms)",
        k.import_support(),
        k.collections(),
        t.elapsed().as_millis()
    );
    let newer = k.import_support().is_some_and(form::Support::newer);
    match &k.form().unwrap().preview {
        form::Preview::Ready(p) => {
            let shown = format!("{p:?}");
            eprintln!(
                "preview: {} {} name {:?}; headers {:?}; query {:?}; body {:?}; auth {:?}; \
                 a fake secret in it: {}",
                p.method,
                p.url,
                p.name,
                p.headers
                    .iter()
                    .map(|h| (&h.key, h.masked))
                    .collect::<Vec<_>>(),
                p.query
                    .iter()
                    .map(|h| (&h.key, h.masked))
                    .collect::<Vec<_>>(),
                p.body.as_ref().map(|b| b.kind.clone()),
                p.auth,
                shown.contains("fake-")
            );
            assert!(!shown.contains("fake-"), "secrets masked by Kludge");
        }
        other => eprintln!("preview: {other:?}"),
    }
    // One import as the form does it; where it went, and the jump to it.
    let import = |k: &mut KludgeSource, c: &str, folder: &str, name: &str| {
        // As typing would: only what changes is edited (an edit
        // withdraws the offer to replace).
        if newer {
            let f = k.form_mut().unwrap();
            for (field, v) in [
                (form::Field::Collection, c),
                (form::Field::Folder, folder),
                (form::Field::Name, name),
            ] {
                if !(field == form::Field::Name && v.is_empty()) && f.text(field) != v {
                    *f.text_mut(field) = v.into();
                    f.edited(field);
                }
            }
        }
        let t = Instant::now();
        k.submit_form(&waker()).unwrap();
        let imp = imported_soon(k);
        let ms = t.elapsed().as_millis();
        let Some(imp) = imp else {
            let f = k.form().unwrap();
            eprintln!(
                "refused in {ms} ms: {:?}; offers --replace: {}",
                f.refused,
                f.offers_replace()
            );
            return None;
        };
        eprintln!(
            "imported in {ms} ms: collection {:?} folder {:?} name {:?} path {:?} new {}",
            imp.collection, imp.folder, imp.name, imp.path, imp.created_collection
        );
        let t = Instant::now();
        k.jump_to(imp.path.clone());
        let (path, row) = jump_soon(k).expect("the jump");
        let rows = k.rows_at(&path, 0, "");
        eprintln!(
            "  jump in {} ms: {:?} row {:?}",
            t.elapsed().as_millis(),
            &k.crumbs(&path)[1..],
            texts(&rows).get(row)
        );
        assert!(
            texts(&rows)[row].ends_with(&imp.name),
            "one row, named as Kludge named it"
        );
        Some(imp)
    };
    if !newer {
        import(&mut k, "", "", "").expect("imported into curl");
        k.close_form();
        return;
    }
    let first = import(&mut k, "Fake Shop", "orders/new", "").expect("a new collection");
    assert!(first.created_collection);
    let again = import(&mut k, "FAKE SHOP", "Orders/New", "second").expect("reused");
    assert_eq!(again.collection, "Fake Shop", "the same collection");
    assert!(!again.created_collection);
    assert!(
        import(&mut k, "Fake Shop", "orders/new", "second").is_none(),
        "taken"
    );
    assert!(k.form().unwrap().offers_replace());
    let replaced = import(&mut k, "Fake Shop", "orders/new", "second").expect("replaced");
    assert_eq!(replaced.path, again.path);
    let slash = import(&mut k, "Fake Shop", "", "GET a/b").expect("a name with /");
    assert_eq!(slash.path, "Fake Shop/GET a/b");
    // Refused before Kludge is asked.
    k.form_mut().unwrap().collection = "a/b".into();
    eprintln!("a/b: {:?}", k.submit_form(&waker()));
    k.close_form();
}

/// A text body is shown as it came, line by line; a body over the cap
/// as it came with a note; a JSON body without a JSON content type still
/// formatted.
#[test]
fn a_body_that_is_not_json_is_shown_as_it_came() {
    let f = super::send_view(SEND_TEXT_JSON, "").unwrap();
    let text: String = f.spans.iter().map(|s| s.text.as_str()).collect();
    assert!(text.ends_with("\npong\nsecond line\n"), "{text}");
    assert_eq!(f.pretty, None);
    assert_eq!(
        super::copy_body(&f, true),
        "not JSON: nothing to pretty-print"
    );
    // JSON with no JSON content type: it parses, so it is formatted.
    let mut j = super::Formatted::default();
    super::body_spans("[1,{\"a\":\"b\"}]", false, &mut j);
    assert_eq!(
        j.pretty.as_deref(),
        Some("[\n  1,\n  {\n    \"a\": \"b\"\n  }\n]")
    );
    // Too big: as it came, said.
    let big = format!("[{}1]", "1,".repeat(super::PRETTY_CAP / 2 + 1));
    let mut b = super::Formatted::default();
    super::body_spans(&big, true, &mut b);
    assert_eq!(b.pretty, None);
    assert!(b.spans[0].dim && b.spans[0].text.contains("over 2 MB"));
    // An empty body says so.
    let mut e = super::Formatted::default();
    super::body_spans("", true, &mut e);
    assert_eq!(e.spans, [Span::dim("(no body)\n")]);
    // A JSON body that does not parse stays as it came.
    let mut bad = super::Formatted::default();
    super::body_spans("{\"a\": 1,}", true, &mut bad);
    assert_eq!(bad.pretty, None);
    assert_eq!(bad.spans[0].text, "{\"a\": 1,}");
}

#[test]
fn history_lists_recent_sends_and_enter_shows_one() {
    let (mut k, f) = fake_http();
    settle(&mut k, &[3], "", |k| !loading(k, &[3]));
    let rows = k.rows_at(&[3], 0, "");
    assert_eq!(texts(&rows)[0], "200 GET pmscratch/search");
    assert_eq!(
        hint_of(&rows[0]),
        "2026-11-05 05:14 · 0 ms · http://127.0.0.1:18082/search"
    );
    assert!(calls(&f).contains(&args(&["http", "history", "-n", "50", "--json"])));
    let Action::Detail(id) = k.activate(&rows[0]) else {
        panic!("Enter shows the entry")
    };
    k.open_detail(id, &waker());
    let d = loaded(&mut k, id);
    assert!(shown(&d).contains("HTTP 200 OK"), "{}", shown(&d));
    assert!(calls(&f).iter().any(|c| c.len() > 3
        && c[..3] == ["http", "history", "show"]
        && !c.contains(&"--reveal".into())));
    // Typed text filters the list.
    assert_eq!(
        texts(&k.rows_at(&[3], 0, "login2")),
        ["200 POST scratch/login2"]
    );
}

/// A runprovider request, as `http ls` lists one.
fn runprovider(f: &Fake, collection: &str) {
    f.imported.lock().unwrap().push(serde_json::json!({
        "collection": collection, "folder": null, "name": "runprovider", "method": "POST",
        "path": format!("{collection}/runprovider"), "url": "{{BASE}}/runprovider/"
    }));
}

#[test]
fn providers_are_listed_filtered_shown_formatted_and_sent_with_the_runprovider_request() {
    let (mut k, f) = fake_http();
    runprovider(&f, "providers");
    settle(&mut k, &[4], "", |k| {
        !loading(k, &[4]) && k.runprovider_candidates().is_some()
    });
    let rows = k.rows_at(&[4], 0, "");
    assert_eq!(
        texts(&rows),
        [
            "Runprovider request: providers/runprovider",
            "not-a-provider",
            "provider-000",
            "provider-001",
            "provider-002"
        ]
    );
    assert_eq!(hint_of(&rows[4]), "saved entry");
    assert!(calls(&f).contains(&args(&["http", "providers", "--json"])));
    // Typing filters (Kludge listed them once).
    assert_eq!(texts(&k.rows_at(&[4], 0, "001")), ["provider-001"]);
    // Enter: the body Kludge would fill, formatted; secrets masked.
    let p = rows[3].clone();
    assert_eq!(k.keys(&p), ["Enter body", "Ctrl+Enter send"]);
    let Action::Detail(id) = k.activate(&p) else {
        panic!("Enter shows the body")
    };
    k.open_detail(id, &waker());
    let t = Instant::now();
    while k.detail(id).unwrap().body == Body::Loading && t.elapsed() < Duration::from_secs(2) {
        k.receive();
        std::thread::sleep(Duration::from_millis(5));
    }
    let d = k.detail(id).unwrap();
    let text = shown(&d);
    assert!(
        text.starts_with("provider provider-001 · body from the schema\n\n{\n  \"input\": {"),
        "{text}"
    );
    assert!(
        text.contains("\"client_secret\": \"••••••••9876\""),
        "{text}"
    );
    assert!(
        k.detail_keys(id)
            .contains(&"Ctrl+j copy pretty".to_string())
    );
    // The send key: the runprovider request with --provider.
    let Some(Op::Run(n)) = k.ctrl_enter(id) else {
        panic!("Ctrl+Enter sends")
    };
    let rid = k.start_run(n, &waker()).unwrap();
    let d = finished(&mut k, rid);
    assert_eq!(
        d.title,
        "provider provider-001: kludge http send providers/runprovider"
    );
    assert!(
        calls(&f).contains(&args(&[
            "http",
            "send",
            "providers/runprovider",
            "-i",
            "--json",
            "--provider",
            "provider-001"
        ])) || calls(&f).iter().any(|c| c.len() > 7
            && c[..7]
                == args(&[
                    "http",
                    "send",
                    "providers/runprovider",
                    "-i",
                    "--json",
                    "--provider",
                    "provider-001"
                ])[..])
    );
    let text = shown(&d);
    assert!(text.starts_with("HTTP 200 OK"), "{text}");
    assert!(
        text.contains("provider provider-001: body from the schema"),
        "Kludge's note, dim below: {text}"
    );
    assert!(
        k.take_status()
            .is_some_and(|s| s.ends_with("HTTP 200 OK  12 ms  120 B"))
    );
}

#[test]
fn with_more_than_one_runprovider_request_the_one_picked_is_kept_per_profile() {
    let (mut k, f) = fake_http();
    // None at all: Kludge's own words, and nothing is sent.
    settle(&mut k, &[4], "", |k| {
        !loading(k, &[4]) && k.runprovider_candidates().is_some()
    });
    let rows = k.rows_at(&[4], 0, "");
    assert_eq!(hint_of(&rows[0]), super::NO_RUNPROVIDER);
    let Some(Op::Run(n)) = k.ctrl_enter(id_of(&rows[2])) else {
        panic!()
    };
    assert_eq!(k.start_run(n, &waker()), None);
    assert_eq!(k.take_status().as_deref(), Some(super::NO_RUNPROVIDER));
    // Two: asked once (the row says so), the pick kept for this profile.
    runprovider(&f, "providers");
    runprovider(&f, "adapt");
    k.reload(&[1]);
    settle(&mut k, &[4], "", |k| {
        k.runprovider_candidates().is_some_and(|c| c.len() == 2)
    });
    assert_eq!(
        texts(&k.rows_at(&[4], 0, ""))[0],
        "Pick the runprovider request"
    );
    assert_eq!(k.start_run(n, &waker()), None);
    assert!(k.take_status().unwrap().contains("pick one first"));
    settle(&mut k, &[4, 0], "", |k| !loading(k, &[4, 0]));
    let picks = k.rows_at(&[4, 0], 0, "");
    assert_eq!(
        texts(&picks),
        ["adapt/runprovider", "providers/runprovider"]
    );
    assert_eq!(
        k.activate(&picks[1]),
        Action::Http(Op::SetRunprovider("providers/runprovider".into()))
    );
    // The panel keeps it (config `http_runprovider`) under this profile.
    settle(&mut k, &[], "", |k| k.active.is_some());
    let mut m = std::collections::BTreeMap::new();
    m.insert(k.profile_name(), "providers/runprovider".to_string());
    k.set_runprovider(&m);
    assert_eq!(
        k.runprovider_path().as_deref(),
        Some("providers/runprovider")
    );
    assert_eq!(
        texts(&k.rows_at(&[4], 0, ""))[0],
        "Runprovider request: providers/runprovider"
    );
    // Another profile has not picked one.
    k.set_profile("dev");
    settle(&mut k, &[4], "", |k| {
        k.runprovider_candidates().is_some_and(|c| c.len() == 2)
    });
    assert_eq!(k.runprovider_path(), None);
}

#[test]
fn without_the_cloud_addon_providers_says_kludges_line() {
    let (mut k, f) = fake_http();
    f.no_cloud.store(true, std::sync::atomic::Ordering::Relaxed);
    settle(&mut k, &[4], "", |k| !loading(k, &[4]));
    let rows = k.rows_at(&[4], 0, "");
    assert_eq!(rows.len(), 1);
    assert!(
        hint_of(&rows[0]).starts_with("http providers: providers (needs the Cloud addon)"),
        "{}",
        hint_of(&rows[0])
    );
}

/// Drive the Edit and send form until `done` (2 s at most); the run view
/// it went to, if it went.
fn drive_edit(k: &mut KludgeSource, done: impl Fn(&KludgeSource) -> bool) -> Option<u64> {
    let t = Instant::now();
    loop {
        if let Some(id) = k.drive_edit_form() {
            return Some(id);
        }
        if done(k) || t.elapsed() > Duration::from_secs(2) {
            return None;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn edit_and_send_needs_kludge_7_3_and_sends_only_what_changed_on_stdin() {
    let (mut k, f) = fake_http();
    *f.version.lock().unwrap() = ":(){:k|:l|:u|:d|:g|:e&};: 7.2.0";
    settle(&mut k, &[1], "", |k| {
        !loading(k, &[1]) && k.version.is_some()
    });
    let row = k.rows_at(&[1, 1, 0], 0, "").remove(0);
    let n = id_of(&row);
    assert!(
        k.keys(&row)
            .contains(&"Ctrl+Shift+Enter edit and send".to_string())
    );
    assert_eq!(k.ctrl_shift_enter(n), Some(Op::EditSend(n as usize)));
    // 7.2.0: the action says what it needs; nothing runs.
    assert_eq!(
        k.begin_edit_send(n as usize, &waker()),
        Err("Edit and send needs Kludge 7.3.0 (this is 7.2.0)".into())
    );
    assert!(k.edit_form().is_none());
    // 7.2.0: Enter is the request as sent.
    assert_eq!(k.keys(&row)[0], "Enter details");
    assert_eq!(k.activate(&row), Action::Detail(n));
    // 7.3.0 (3.30.0): Enter opens the form; Ctrl+Shift+Enter, its alias,
    // is no longer on the row.
    k.version = Some((7, 3, 0));
    assert_eq!(
        k.keys(&row)[..2],
        ["Enter open (edit before sending)", "Ctrl+Enter send"]
    );
    assert!(
        !k.keys(&row)
            .contains(&"Ctrl+Shift+Enter edit and send".to_string())
    );
    assert_eq!(k.activate(&row), Action::Http(Op::EditSend(n as usize)));
    assert_eq!(k.ctrl_shift_enter(n), Some(Op::EditSend(n as usize)));
    assert_eq!(k.ctrl_enter(n), Some(Op::Run(n as usize)));
    // The form, from `http show --json` (masked, never --reveal).
    k.begin_edit_send(n as usize, &waker()).unwrap();
    drive_edit(&mut k, |k| {
        k.edit_form().unwrap().state != super::edit::EditState::Loading
    });
    let show = calls(&f)
        .into_iter()
        .find(|c| c.len() > 3 && c[..2] == ["http", "show"] && c.contains(&"--json".into()))
        .unwrap();
    assert!(!show.contains(&"--reveal".into()));
    let form = k.edit_form_mut().unwrap();
    assert_eq!(form.headers[1].value, "Bearer ********");
    assert!(form.body.starts_with("{\n  \"password\""), "pretty JSON");
    // Change a header and remove one; the masked one is left alone.
    form.headers[0].value = "k2".into();
    form.remove_header(3);
    k.submit_edit_send(&waker()).unwrap();
    let id = drive_edit(&mut k, |_| false).expect("it went");
    assert!(k.edit_form().is_none(), "the form goes once Kludge took it");
    let d = finished(&mut k, id);
    assert_eq!(d.title, "kludge http send GET ping (edited)");
    let (sent, patch) = f
        .inputs
        .lock()
        .unwrap()
        .iter()
        .find(|(a, _)| a.contains(&"--edit".into()))
        .cloned()
        .unwrap();
    assert_eq!(
        &sent[..7],
        &args(&[
            "http",
            "send",
            "cfaas-local (no AWS)/agentcore-addition/ping",
            "-i",
            "--json",
            "--edit",
            "-"
        ])[..]
    );
    assert_eq!(patch, r#"{"headers":{"X-Keep":"k2","X-Off":null}}"#);
    assert!(
        calls(&f).iter().flatten().all(|a| !a.contains("k2")),
        "the patch only on stdin"
    );
    // Nothing changed: `{}`, as saved.
    k.begin_edit_send(n as usize, &waker()).unwrap();
    drive_edit(&mut k, |k| {
        k.edit_form().unwrap().state != super::edit::EditState::Loading
    });
    k.submit_edit_send(&waker()).unwrap();
    let id = drive_edit(&mut k, |_| false).unwrap();
    let d = finished(&mut k, id);
    assert_eq!(
        d.title,
        "kludge http send GET ping (as saved: nothing changed)"
    );
    assert_eq!(f.inputs.lock().unwrap().last().unwrap().1, "{}");
    // Kludge refuses an edit (exit 2): its line under the form, which
    // stays.
    f.refuse_edit.store(true, Ordering::Relaxed);
    k.begin_edit_send(n as usize, &waker()).unwrap();
    drive_edit(&mut k, |k| {
        k.edit_form().unwrap().state != super::edit::EditState::Loading
    });
    k.edit_form_mut().unwrap().method = "PUT".into();
    k.submit_edit_send(&waker()).unwrap();
    assert_eq!(
        drive_edit(&mut k, |k| k.edit_form().is_some_and(|f| f.error.is_some())),
        None
    );
    let form = k.edit_form().unwrap();
    assert_eq!(form.state, super::edit::EditState::Ready);
    assert_eq!(
        form.error,
        Some((
            None,
            "kludge: http send --edit: unknown field `bogus`".into()
        ))
    );
    // A secret changed but still masked never reaches Kludge.
    let before = f.inputs.lock().unwrap().len();
    k.edit_form_mut().unwrap().url = "{{BASE}}/echo?token=********&q=9".into();
    assert_eq!(
        k.submit_edit_send(&waker()),
        Err(super::edit::SECRET_FIELD.into())
    );
    assert_eq!(f.inputs.lock().unwrap().len(), before);
}

// ───────── 3.19.0: Open in Kludge ─────────

#[test]
fn open_in_kludge_opens_the_request_with_7_4_and_the_tab_before() {
    let (mut k, f) = fake_http();
    *f.version.lock().unwrap() = "kludge 7.4.0";
    settle(&mut k, &[1], "", |k| {
        !loading(k, &[1]) && k.version.is_some()
    });
    let row = k.rows_at(&[1, 1, 0], 0, "").remove(0);
    let n = id_of(&row);
    assert!(
        k.keys(&row)
            .contains(&"Ctrl+Shift+e open in Kludge".to_string())
    );
    let (op, older) = k.open_request(n).expect("a request");
    let Op::Pick { argv, root } = op else {
        panic!("the place picker: {op:?}")
    };
    assert_eq!(older, None);
    assert_eq!(root, None);
    assert_eq!(
        &argv[1..5],
        ["--tab", "http", "--request", argv[4].as_str()]
    );
    assert!(argv[4].contains('/'), "a collection path: {}", argv[4]);
    // HTTP's profile goes with it when one is picked.
    k.set_profile("dev");
    let (Op::Pick { argv, .. }, _) = k.open_request(n).unwrap() else {
        unreachable!()
    };
    assert_eq!(&argv[5..], ["--profile", "dev"]);
    // Before 7.4.0: Kludge's HTTP tab, and why it is only the tab.
    k.set_version((7, 3, 0));
    let (Op::Pick { argv, .. }, older) = k.open_request(n).unwrap() else {
        unreachable!()
    };
    assert_eq!(&argv[1..], ["http"]);
    assert_eq!(older, Some(super::OPEN_OLDER));
    // Not a request: nothing.
    assert_eq!(k.open_request(1), None);
}

#[test]
fn a_json_files_pick_runs_kludge_on_it_and_a_new_one_drops_the_old() {
    let (mut k, _) = fake_http();
    let dir = crate::paths::test_dir("http-open-file");
    let a = dir.join("a.json");
    let b = dir.join("b.json");
    std::fs::write(&a, "{}").unwrap();
    std::fs::write(&b, "[]").unwrap();
    let Op::Pick { argv, root } = k.open_file(a.clone()) else {
        unreachable!()
    };
    assert_eq!(argv[1], a.to_string_lossy());
    assert_eq!(root, None);
    k.open_file(b.clone());
    assert!(
        !a.exists(),
        "an abandoned pick's file goes when another comes"
    );
    assert!(b.exists());
    let _ = std::fs::remove_dir_all(&dir);
}

// ───────── 3.21.0: any view's JSON, as a send's body ─────────

/// What a view shows: secrets masked.
fn masked(spans: &[Span]) -> String {
    spans
        .iter()
        .map(|s| {
            if s.secret {
                crate::sources::mask(&s.text)
            } else {
                s.text.clone()
            }
        })
        .collect()
}

#[test]
fn json_text_formats_json_alone_and_says_so_for_a_json_string() {
    use super::{FROM_STRING, json_text};
    for not in [
        "",
        "hello",
        "{broken",
        "[1,]",
        "42",
        "\"just a string\"",
        "\"[nope\"",
    ] {
        assert!(json_text(not, false).is_none(), "{not:?}");
    }
    let f = json_text("  {\"b\":1,\"a\":[true,null]}\n", false).unwrap();
    assert_eq!(
        masked(&f.spans),
        "{\n  \"b\": 1,\n  \"a\": [\n    true,\n    null\n  ]\n}\n"
    );
    assert_eq!(f.raw, "  {\"b\":1,\"a\":[true,null]}\n", "copied as stored");
    assert!(!f.secret);
    // One JSON string that holds JSON: formatted, and said so.
    let f = json_text(r#""{\"k\":[1,2]}""#, false).unwrap();
    assert_eq!(
        masked(&f.spans),
        format!("{FROM_STRING}\n\n{{\n  \"k\": [\n    1,\n    2\n  ]\n}}\n")
    );
    assert!(f.spans[0].dim);
    assert_eq!(
        f.pretty.as_deref(),
        Some("{\n  \"k\": [\n    1,\n    2\n  ]\n}")
    );
    // Over the cap: as it came.
    let big = format!("[{}1]", "1,".repeat(super::PRETTY_CAP / 2));
    assert!(json_text(&big, false).is_none());
}

#[test]
fn json_strings_in_json_are_formatted_below_under_their_path() {
    use super::{NESTED_MAX, json_text};
    let src = r#"{"id":7,"empty":"{}","list":"[1,2]","text":"{ not json","deep":{"cfg":"{\"a\":{\"b\":1}}"}}"#;
    let f = json_text(src, false).unwrap();
    let text = masked(&f.spans);
    assert!(
        text.contains("\n.list: formatted from a JSON string\n[\n  1,\n  2\n]\n"),
        "{text}"
    );
    assert!(text.contains(
        "\n.deep.cfg: formatted from a JSON string\n{\n  \"a\": {\n    \"b\": 1\n  }\n}\n"
    ));
    assert!(
        !text.contains(".empty:"),
        "`{{}}` is one line: nothing to show"
    );
    assert!(!text.contains(".text:"), "not JSON");
    // Each is a block of its own: the viewer folds and copies it.
    let doc = super::jsonview::Doc::from_spans(&f.spans).unwrap();
    let roots = (0..doc.len())
        .filter(|&i| doc.path(i).as_deref() == Some("."))
        .count();
    assert_eq!(roots, 3, "the item and its two strings");
    // At most NESTED_MAX of them.
    let many: Vec<String> = (0..NESTED_MAX + 5)
        .map(|i| format!("\"k{i}\":\"[{i},0]\""))
        .collect();
    let f = json_text(&format!("{{{}}}", many.join(",")), false).unwrap();
    assert_eq!(
        masked(&f.spans)
            .matches("formatted from a JSON string")
            .count(),
        NESTED_MAX
    );
}

#[test]
fn a_secret_stays_masked_formatted_copied_and_exported() {
    use super::json_text;
    use super::jsonview::Doc;
    // A Vault-like value: a field named secret, and a JSON string whose
    // JSON holds a token (escaped: its own line cannot show it).
    let src = r#"{"path":"secret/fake/app","data":{"db_password":"fake-vault-pass-0005","note":"ok"},"blob":"{\"api_token\":\"fake-vault-token-0006\"}"}"#;
    let f = json_text(src, false).unwrap();
    let shown = masked(&f.spans);
    for fake in ["fake-vault-pass-0005", "fake-vault-token-0006"] {
        assert!(!shown.contains(fake), "{fake} shown: {shown}");
    }
    assert!(f.secret, "Ctrl+c keeps it out of the clipboard history");
    let doc = Doc::from_spans(&f.spans).unwrap();
    for i in 0..doc.len() {
        for copy in [doc.value(i), doc.block_text(i)].into_iter().flatten() {
            assert!(
                !copy.contains("fake-vault-pass-0005") && !copy.contains("fake-vault-token-0006"),
                "line {i} copies {copy}"
            );
        }
    }
    // Open in Kludge writes the block as `block_text` gives it.
    let dir = crate::paths::test_dir("json-export-masked");
    let file =
        crate::outside::write_private(&dir, "json", "json", &doc.block_text(0).unwrap()).unwrap();
    let written = std::fs::read_to_string(&file).unwrap();
    assert!(
        written.contains("\"db_password\": \"••••••••0005\""),
        "{written}"
    );
    assert!(!written.contains("fake-vault"));
    let _ = std::fs::remove_dir_all(&dir);
    // A secret as a whole (a revealed DB value): every piece secret, so
    // the viewer masks every copy, and shows it only revealed.
    let f = json_text(r#"{"user":"fake","pin":"fake-pin-000007"}"#, true).unwrap();
    assert!(f.secret);
    assert!(
        f.spans
            .iter()
            .filter(|s| !s.text.trim().is_empty())
            .all(|s| s.secret)
    );
    let doc = Doc::from_spans(&f.spans).unwrap();
    for i in 0..doc.len() {
        assert!(
            !doc.shown(i, false).contains("fake"),
            "hidden: {}",
            doc.shown(i, false)
        );
        for copy in [doc.value(i), doc.block_text(i)].into_iter().flatten() {
            assert!(!copy.contains("fake-pin"), "{copy}");
        }
    }
    assert!(doc.shown(2, true).contains("fake-pin-000007"), "revealed");
}

// ───────── 3.24.0: Import from a link…, and Auth in Edit and send ─────────

/// The Import from a link… level (HTTP's 8th row).
const LINK_AT: usize = 8;

/// The link level's rows for `q`, once `done` holds.
fn link_rows(k: &mut KludgeSource, q: &str, done: impl Fn(&[Row]) -> bool) -> Vec<Row> {
    let t = Instant::now();
    loop {
        k.visit(&[LINK_AT], q, &waker());
        k.receive();
        let rows = k.rows_at(&[LINK_AT], 0, q);
        if done(&rows) || t.elapsed() > Duration::from_secs(2) {
            return rows;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// The fake Kludge says it is 7.7.0, and the source has asked.
fn on_77(k: &mut KludgeSource, f: &Fake) {
    *f.version.lock().unwrap() = "kludge 7.7.0";
    settle(k, &[], "", |k| k.version == Some((7, 7, 0)));
}

fn has(rows: &[Row], t: &str) -> bool {
    texts(rows).iter().any(|x| x == t)
}

/// A dim row's words (its hint), as `texts` shows them.
fn dim(t: &str) -> String {
    format!("({t})")
}

/// Kludge's status lines until one starts with `want`.
fn status_starting(k: &mut KludgeSource, want: &str) -> String {
    let t = Instant::now();
    let mut seen = Vec::new();
    while t.elapsed() < Duration::from_secs(2) {
        k.receive();
        while let Some(s) = k.take_status() {
            if s.starts_with(want) {
                return s;
            }
            seen.push(s);
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("no status {want:?} in {seen:?}")
}

#[test]
fn import_from_a_link_needs_kludge_7_7_and_passes_the_url_as_its_own_argument() {
    let (mut k, f) = fake_http();
    *f.version.lock().unwrap() = "kludge 7.6.0";
    settle(&mut k, &[], "", |k| k.version.is_some());
    let top = k.rows_at(&[], 0, "");
    assert_eq!(texts(&top)[LINK_AT], "Import from a link…");
    let row = &top[LINK_AT];
    assert_eq!(hint_of(row), super::link::LINK_OLDER);
    assert_eq!(k.activate(row), Action::Descend(LINK_AT));
    let at = [LINK_AT];
    k.visit(&at, "http://localhost:8000/docs", &waker());
    assert_eq!(
        texts(&k.rows_at(&at, 0, "http://localhost:8000/docs")),
        [dim(super::link::LINK_OLDER)]
    );
    assert!(
        !calls(&f)
            .iter()
            .any(|c| c.starts_with(&args(&["http", "import"])))
    );
    // 7.7.0: the prompt, then the link's row.
    k.version_asked = false;
    on_77(&mut k, &f);
    let rows = link_rows(&mut k, "", |_| true);
    assert_eq!(texts(&rows), [dim(super::link::PROMPT)]);
    let url = "http://localhost:8000/docs";
    let rows = link_rows(&mut k, url, |r| has(r, &format!("Import {url}")));
    assert_eq!(
        hint_of(&rows[0]),
        format!("Enter imports it: kludge http import {url} --json")
    );
    let n = id_of(&rows[0]) as usize;
    assert_eq!(k.activate(&rows[0]), Action::Http(Op::ImportLink(n)));
    // Typing makes no call; Enter imports, once.
    assert!(
        !calls(&f)
            .iter()
            .any(|c| c.starts_with(&args(&["http", "import"])))
    );
    assert_eq!(
        k.import_link(n, &waker()).as_deref(),
        Some("importing http://localhost:8000/docs…")
    );
    assert_eq!(
        status_starting(&mut k, "Imported"),
        "Imported Orders API: 12 added, 3 updated, 1 removed, 4 kept"
    );
    let imports: Vec<Vec<String>> = calls(&f)
        .into_iter()
        .filter(|c| c.starts_with(&args(&["http", "import"])))
        .collect();
    assert_eq!(imports, [args(&["http", "import", url, "--json"])]);
    // The result, and Enter opens the collection.
    let rows = link_rows(&mut k, url, |r| texts(r)[0].starts_with("Imported"));
    assert_eq!(
        texts(&rows),
        ["Imported Orders API: 12 added, 3 updated, 1 removed, 4 kept"]
    );
    assert_eq!(k.keys(&rows[0]), ["Enter open the collection"]);
    assert_eq!(
        k.activate(&rows[0]),
        Action::Http(Op::OpenCollection("Orders API".into()))
    );
    // Not a link: said, nothing runs.
    let rows = link_rows(&mut k, "localhost:8000/docs", |r| !r.is_empty());
    assert_eq!(hint_of(&rows[0]), "a link starts with http:// or https://");
    let n = id_of(&rows[0]) as usize;
    assert_eq!(
        k.import_link(n, &waker()).as_deref(),
        Some("a link starts with http:// or https://")
    );
    assert_eq!(
        calls(&f)
            .iter()
            .filter(|c| c.starts_with(&args(&["http", "import"])))
            .count(),
        1
    );
}

#[test]
fn opening_a_collection_lands_inside_it_once_http_is_listed() {
    let (mut k, _) = fake_http();
    k.jump_to("MyTestCollection".into());
    settle(&mut k, &[1], "", |k| !loading(k, &[1]));
    assert_eq!(k.take_jump(), Some((vec![1, 2], 0)));
}

#[test]
fn a_401_offers_the_presets_and_paste_a_token_and_a_preset_retries() {
    let (mut k, f) = fake_http();
    f.v77.store(true, Ordering::Relaxed);
    on_77(&mut k, &f);
    let url = "http://localhost:8000/secured/docs";
    let rows = link_rows(&mut k, url, |r| !r.is_empty() && !loading_rows(r));
    let n = id_of(&rows[0]) as usize;
    k.import_link(n, &waker());
    assert_eq!(
        status_starting(&mut k, "kludge: http import"),
        "kludge: http import: http://localhost:8000/secured/docs answered 401 Unauthorized: pick \
         a token preset, or paste a token"
    );
    // The presets, listed once; one that does not resolve dim with its
    // reason; Paste a token last.
    let rows = link_rows(&mut k, url, |r| has(r, "Qa"));
    assert_eq!(
        texts(&rows),
        [
            dim(
                "kludge: http import: http://localhost:8000/secured/docs answered 401 \
                 Unauthorized · pick a token for it"
            ),
            "Qa".into(),
            "Okta dev".into(),
            dim("JWT: set JWT_OAUTH_CLIENT_ID in the HTTP profile"),
            "Paste a token".into(),
        ]
    );
    assert!(
        ["cached, ", "fetches a token"]
            .iter()
            .any(|w| hint_of(&rows[1]).starts_with(w))
    );
    assert_eq!(hint_of(&rows[2]), "fetches a token");
    assert_eq!(k.activate(&rows[3]), Action::Nothing, "not picked");
    for _ in 0..5 {
        link_rows(&mut k, url, |_| true);
    }
    assert_eq!(
        calls(&f)
            .iter()
            .filter(|c| c.starts_with(&args(&["http", "presets"])))
            .count(),
        1,
        "listed once, not per frame"
    );
    // A preset: the same import with `--preset QA`.
    let n = id_of(&rows[1]) as usize;
    assert_eq!(k.keys(&rows[1]), ["Enter import with this preset"]);
    assert_eq!(k.activate(&rows[1]), Action::Http(Op::ImportLink(n)));
    assert_eq!(
        k.import_link(n, &waker()).as_deref(),
        Some("importing http://localhost:8000/secured/docs with preset QA…")
    );
    status_starting(&mut k, "Imported Orders API");
    assert!(
        calls(&f)
            .iter()
            .any(|c| c == &args(&["http", "import", url, "--preset", "QA", "--json"]))
    );
}

fn loading_rows(r: &[Row]) -> bool {
    texts(r).iter().any(|t| t.contains("asking Kludge"))
}

#[test]
fn a_pasted_token_goes_on_stdin_only_and_starts_as_the_clip_copied_last() {
    use super::link::{ClipToken, TokenKind};
    use crate::sources::env::KeyEditor;
    let (mut k, f) = fake_http();
    f.v77.store(true, Ordering::Relaxed);
    on_77(&mut k, &f);
    let jwt = "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiJmYWtlIn0.c2lnbmF0dXJlLWZha2U";
    k.set_clipboard_token(Some(ClipToken {
        value: zeroize::Zeroizing::new(jwt.into()),
        kind: TokenKind::Jwt,
        at: std::time::SystemTime::now(),
    }));
    let url = "http://localhost:8000/secured/docs";
    let rows = link_rows(&mut k, url, |r| !r.is_empty() && !loading_rows(r));
    k.import_link(id_of(&rows[0]) as usize, &waker());
    let rows = link_rows(&mut k, url, |r| has(r, "Paste a token"));
    let paste = rows
        .iter()
        .find(|r| texts(std::slice::from_ref(r))[0] == "Paste a token")
        .unwrap();
    assert_eq!(
        hint_of(paste),
        "hidden, sent on stdin, never saved; a JWT copied just now is in it"
    );
    let n = id_of(paste) as usize;
    assert_eq!(k.activate(paste), Action::Http(Op::LinkToken(n)));
    k.begin_link_token(n);
    // The panel's value field: a password, starting as the clip.
    assert_eq!(k.edit_secret(), Some(true));
    assert!(k.secret_fixed());
    assert_eq!(k.save_words(), "Enter import with it");
    let hint = k.edit_hint(false).unwrap();
    assert!(
        hint.contains("a JWT copied just now is in it, hidden"),
        "{hint}"
    );
    assert!(!hint.contains("eyJ"), "the hint never holds the token");
    assert_eq!(k.take_edit_value(), Some(Ok(jwt.to_string())));
    assert_eq!(k.take_edit_value(), None, "once");
    // Kludge's mask is refused before anything runs.
    assert_eq!(
        k.save_edit("Bearer ********", &waker()).as_deref(),
        Some(super::link::MASKED_TOKEN)
    );
    // The token typed over it: `--token -`, the token on stdin only.
    k.begin_link_token(n);
    let said = k.save_edit(PASTED_TOKEN, &waker()).unwrap();
    assert_eq!(said, format!("importing {url} with the token pasted…"));
    assert!(!said.contains(PASTED_TOKEN));
    status_starting(&mut k, "Imported Orders API");
    let (sent, input) = f
        .inputs
        .lock()
        .unwrap()
        .iter()
        .find(|(a, _)| a.contains(&"--token".into()))
        .cloned()
        .unwrap();
    assert_eq!(
        sent,
        args(&["http", "import", url, "--token", "-", "--json"])
    );
    assert_eq!(input, PASTED_TOKEN);
    // In no argv, and not in what the log says of any call (its verb and
    // Kludge's stderr: `import_call`, `cli::call`).
    for c in calls(&f) {
        assert!(
            !c.iter()
                .any(|a| a.contains(PASTED_TOKEN) || a.contains(jwt)),
            "{c:?}"
        );
        assert!(!crate::sources::cli::verb_of(&c).contains(PASTED_TOKEN));
    }
    assert!(!LINK_401.contains(PASTED_TOKEN));
    // Esc on the field drops it.
    k.begin_link_token(n);
    k.cancel_edit();
    assert_eq!(k.edit_secret(), None);
}

#[test]
fn the_auth_row_picks_as_saved_a_preset_or_a_pasted_token_for_one_send() {
    use super::edit::{AuthPick, EditField, EditState};
    let (mut k, f) = fake_http();
    f.v77.store(true, Ordering::Relaxed);
    *f.version.lock().unwrap() = "kludge 7.6.0";
    settle(&mut k, &[1], "", |k| {
        !loading(k, &[1]) && k.version.is_some()
    });
    let row = k.rows_at(&[1, 1, 0], 0, "").remove(0);
    let n = id_of(&row) as usize;
    // 7.6.0: no Auth row.
    k.begin_edit_send(n, &waker()).unwrap();
    drive_edit(&mut k, |k| {
        k.edit_form().unwrap().state != EditState::Loading
    });
    let form = k.edit_form().unwrap();
    assert!(!form.auth_shown);
    assert!(!form.fields().contains(&EditField::Auth));
    assert!(
        !calls(&f)
            .iter()
            .any(|c| c.starts_with(&args(&["http", "presets"])))
    );
    // 7.7.0: Auth first, as saved; its presets listed.
    k.version = Some((7, 7, 0));
    k.set_clipboard_token(Some(super::link::ClipToken {
        value: zeroize::Zeroizing::new("fake_clip_tok_1a2b3c4d5e6f7a8b".into()),
        kind: super::link::TokenKind::Opaque,
        at: std::time::SystemTime::now(),
    }));
    k.begin_edit_send(n, &waker()).unwrap();
    drive_edit(&mut k, |k| {
        let f = k.edit_form().unwrap();
        f.state != EditState::Loading && f.presets.is_some()
    });
    let form = k.edit_form_mut().unwrap();
    assert_eq!(form.fields()[0], EditField::Auth);
    assert_eq!(
        form.auth_words(),
        "As saved: bearer (preset QA, from collection Orders API)"
    );
    // The saved preset is not offered again; JWT does not resolve.
    assert_eq!(
        form.auth_choices(),
        [
            AuthPick::Saved,
            AuthPick::Preset("OKTA_DEV".into()),
            AuthPick::Paste
        ]
    );
    assert_eq!(form.patch().as_deref(), Ok("{}"));
    assert!(!form.set_by_auth(1));
    form.cycle_auth(false);
    assert_eq!(form.auth, AuthPick::Preset("OKTA_DEV".into()));
    assert_eq!(
        form.auth_words(),
        "Preset Okta dev (OKTA_DEV): fetches a token"
    );
    assert_eq!(
        form.patch().as_deref(),
        Ok(r#"{"auth":{"preset":"OKTA_DEV"}}"#)
    );
    // The Authorization header is Auth's now: dim, "set by Auth".
    assert_eq!(form.headers[1].name, "Authorization");
    assert!(form.set_by_auth(1) && !form.set_by_auth(0));
    // Paste a token: a field of its own, the clip in it.
    form.cycle_auth(false);
    assert_eq!(form.auth, AuthPick::Paste);
    assert_eq!(form.fields()[..2], [EditField::Auth, EditField::AuthToken]);
    assert!(form.token_is_clip());
    assert!(
        !format!("{form:?}").contains("fake_clip_tok"),
        "never printed"
    );
    // Merged with the other edits, auth first.
    form.method = "POST".into();
    assert_eq!(
        form.patch().as_deref(),
        Ok(r#"{"auth":{"bearer":"fake_clip_tok_1a2b3c4d5e6f7a8b"},"method":"POST"}"#)
    );
    *form.text_mut(EditField::AuthToken).unwrap() = "Bearer ********".into();
    assert_eq!(
        form.patch().unwrap_err(),
        (Some(EditField::AuthToken), super::link::MASKED_TOKEN.into())
    );
    form.text_mut(EditField::AuthToken).unwrap().clear();
    assert_eq!(form.patch().unwrap_err().0, Some(EditField::AuthToken));
    // Back round to As saved.
    form.cycle_auth(false);
    assert_eq!(form.auth, AuthPick::Saved);
    form.cycle_auth(true);
    assert_eq!(form.auth, AuthPick::Paste);
    // A masked token is refused before anything is sent.
    *form.text_mut(EditField::AuthToken).unwrap() = "********".into();
    let before = f.inputs.lock().unwrap().len();
    assert_eq!(
        k.submit_edit_send(&waker()),
        Err(super::link::MASKED_TOKEN.into())
    );
    assert_eq!(f.inputs.lock().unwrap().len(), before);
    // The pasted one goes on stdin only.
    let form = k.edit_form_mut().unwrap();
    *form.text_mut(EditField::AuthToken).unwrap() = PASTED_TOKEN.into();
    form.method = "GET".into();
    k.submit_edit_send(&waker()).unwrap();
    drive_edit(&mut k, |_| false).expect("it went");
    let (_, patch) = f
        .inputs
        .lock()
        .unwrap()
        .iter()
        .rfind(|(a, _)| a.contains(&"--edit".into()))
        .cloned()
        .unwrap();
    assert_eq!(
        patch,
        format!(r#"{{"auth":{{"bearer":"{PASTED_TOKEN}"}}}}"#)
    );
    assert!(
        calls(&f)
            .iter()
            .flatten()
            .all(|a| !a.contains(PASTED_TOKEN))
    );
}

// ───────── 3.26.0: flows, export, the curl import that adds a flow ─────────

/// Collections, and `flows` (the 8.1.0 tests' collection) in it.
const COLLECTIONS: usize = 1;
const FLOWS: usize = 3;
/// HTTP's Export a collection… row.
const EXPORT_AT: usize = 9;

/// The fake Kludge says it is `version`, the `flows` collection is in
/// `http ls`, and the source has asked and listed.
fn on_version(k: &mut KludgeSource, f: &Fake, version: &'static str) {
    *f.version.lock().unwrap() = version;
    flows_collection(f);
    let want = parse::version(version);
    settle(k, &[COLLECTIONS], "", |k| {
        k.version == want && !loading(k, &[COLLECTIONS])
    });
}

fn entries_calls(f: &Fake) -> Vec<Vec<String>> {
    calls(f)
        .into_iter()
        .filter(|c| c.len() >= 2 && c[..2] == ["http", "entries"])
        .collect()
}

/// The `flows` collection's level once Kludge said which requests have
/// flows.
fn flows_level(k: &mut KludgeSource) -> Vec<Row> {
    let at = [COLLECTIONS, FLOWS];
    settle(k, &at, "", |k| {
        k.rows_at(&at, 0, "")
            .iter()
            .any(|r| matches!(r, Row::Node { tag, .. } if tag == "flows"))
    });
    k.rows_at(&at, 0, "")
}

/// The flows of `flows/executeFlow` (its level loaded).
fn execute_flows(k: &mut KludgeSource) -> (Vec<usize>, Vec<Row>) {
    let rows = flows_level(k);
    let i = texts(&rows)
        .iter()
        .position(|t| t == "POST executeFlow")
        .unwrap();
    let Action::Descend(c) = k.activate(&rows[i]) else {
        panic!("a request with flows opens a level: {:?}", rows[i])
    };
    let at = vec![COLLECTIONS, FLOWS, c];
    settle(k, &at, "", |k| !loading(k, &at));
    let rows = k.rows_at(&at, 0, "");
    (at, rows)
}

#[test]
fn only_a_collection_with_flows_opens_a_request_and_one_call_per_level() {
    let (mut k, f) = fake_http();
    on_version(&mut k, &f, "kludge 8.1.0");
    assert_eq!(
        texts(&k.rows_at(&[COLLECTIONS], 0, ""))[FLOWS],
        "flows",
        "the collection"
    );
    assert!(entries_calls(&f).is_empty(), "Collections asks nothing");
    // Entering `flows`: `http entries flows --json`, once, however often
    // the level is visited or typed in.
    let rows = flows_level(&mut k);
    for q in ["e", "ex", "exe"] {
        k.visit(&[COLLECTIONS, FLOWS], q, &waker());
        let _ = k.rows_at(&[COLLECTIONS, FLOWS], 0, q);
    }
    assert_eq!(
        entries_calls(&f),
        [args(&["http", "entries", "flows", "--json"])]
    );
    assert_eq!(
        texts(&rows),
        ["POST executeFlow", "GET previewFlow", "GET listFlows"]
    );
    for r in &rows {
        assert!(
            matches!(r, Row::Node { child: Some(_), tag, .. } if tag == "flows"),
            "{r:?}"
        );
    }
    assert_eq!(
        k.keys(&rows[0]),
        [
            "Enter its flows",
            "Ctrl+Enter send as saved",
            "Ctrl+Shift+Enter edit and send",
            "Ctrl+c copy curl",
            "Ctrl+Shift+e open in Kludge"
        ]
    );
    // Still a request: Ctrl+Enter sends it as saved.
    assert_eq!(
        k.ctrl_enter(id_of(&rows[0])),
        Some(Op::Run(id_of(&rows[0]) as usize))
    );
    // A search still finds it as a request.
    let hits = k.rows_at(&[COLLECTIONS], 0, "executeflow");
    assert_eq!(texts(&hits), ["POST executeFlow"]);
    // Its level: `As saved`, then the flows that apply (Kludge's rule),
    // their vars dim beside them: one call when it is entered.
    let (at, flows) = execute_flows(&mut k);
    assert_eq!(texts(&flows), ["As saved", "nightly-sync", "5678"]);
    assert_eq!(
        flows.iter().map(hint_of).collect::<Vec<_>>(),
        [
            "send it without a flow",
            "FLOW_ID=1234",
            "FLOW_ID=5678 REGION=us-east-1"
        ]
    );
    for q in ["n", "ni"] {
        k.visit(&at, q, &waker());
    }
    assert_eq!(
        entries_calls(&f),
        [
            args(&["http", "entries", "flows", "--json"]),
            args(&["http", "entries", "flows/executeFlow", "--json"])
        ]
    );
    // A collection with none is as before: its requests are leaves
    // (3.30.0: Enter opens one editable).
    settle(&mut k, &[COLLECTIONS, 1], "", |_| {
        entries_calls(&f).len() == 3
    });
    settle(&mut k, &[COLLECTIONS, 1, 0], "", |k| {
        !loading(k, &[COLLECTIONS, 1, 0])
    });
    std::thread::sleep(Duration::from_millis(20));
    k.receive();
    assert_eq!(
        entries_calls(&f)[2],
        args(&["http", "entries", "cfaas-local (no AWS)", "--json"])
    );
    let ping = k.rows_at(&[COLLECTIONS, 1, 0], 0, "").remove(0);
    assert!(matches!(&ping, Row::Node { child: None, .. }));
    assert_eq!(
        k.activate(&ping),
        Action::Http(Op::EditSend(id_of(&ping) as usize))
    );
    // `http ls` again (an import): asked again on the next entry.
    k.reload_http();
    flows_level(&mut k);
    assert_eq!(entries_calls(&f).len(), 4);
}

#[test]
fn before_kludge_8_1_no_request_lists_flows_and_nothing_is_asked() {
    let (mut k, f) = fake_http();
    on_version(&mut k, &f, "kludge 8.0.0");
    settle(&mut k, &[COLLECTIONS, FLOWS], "", |k| {
        !loading(k, &[COLLECTIONS, FLOWS])
    });
    std::thread::sleep(Duration::from_millis(20));
    k.visit(&[COLLECTIONS, FLOWS], "", &waker());
    let rows = k.rows_at(&[COLLECTIONS, FLOWS], 0, "");
    assert!(
        rows.iter()
            .all(|r| matches!(r, Row::Node { child: None, .. }))
    );
    assert!(entries_calls(&f).is_empty());
}

/// 3.30.0: Enter on a flow or `As saved` opens it editable; Ctrl+Enter
/// sends with it (or without) at once.
#[test]
fn a_flow_sends_with_entry_shift_enter_edits_it_and_as_saved_sends_without() {
    let (mut k, f) = fake_http();
    on_version(&mut k, &f, "kludge 8.1.0");
    let (_, rows) = execute_flows(&mut k);
    let (saved, flow) = (&rows[0], &rows[1]);
    assert_eq!(
        k.keys(flow),
        [
            "Enter open (edit before sending)",
            "Ctrl+Enter send with it",
            "Ctrl+Backspace delete"
        ]
    );
    assert_eq!(
        k.keys(saved),
        [
            "Enter open (edit before sending)",
            "Ctrl+Enter send as saved"
        ]
    );
    // Enter: the form; Ctrl+Enter: `http send <path> --entry <name>`, in
    // a run view.
    let n = id_of(flow) as usize;
    assert_eq!(k.activate(flow), Action::Http(Op::EditSend(n)));
    assert_eq!(k.ctrl_enter(n as u64), Some(Op::Run(n)));
    let id = k.start_run(n, &waker()).unwrap();
    let d = finished(&mut k, id);
    assert_eq!(
        d.title,
        "kludge http send flows/executeFlow --entry nightly-sync"
    );
    let sends = calls_of(&f, ["http", "send"]);
    assert_eq!(
        sends.last().unwrap(),
        &args(&[
            "http",
            "send",
            "flows/executeFlow",
            "-i",
            "--json",
            "--entry",
            "nightly-sync"
        ])
    );
    // As saved: Enter the request's form; Ctrl+Enter its own send, no
    // `--entry`.
    let Action::Http(Op::EditSend(of)) = k.activate(saved) else {
        panic!("As saved opens the request's form")
    };
    assert_eq!(k.ctrl_enter(id_of(saved)), Some(Op::Run(of)));
    // The flow's request as sent (the form's Ctrl+d, 3.30.0): `http show
    // --entry`, masked; Ctrl+e asks again with `--reveal`.
    k.open_detail(n as u64, &waker());
    let d = loaded(&mut k, n as u64);
    assert_eq!(
        d.body,
        Body::Text {
            text: "GET flows/executeFlow with nightly-sync: X-Api-Key: ********".into(),
            truncated: false
        }
    );
    assert!(calls(&f).contains(&args(&[
        "http",
        "show",
        "flows/executeFlow",
        "--entry",
        "nightly-sync"
    ])));
    assert!(k.can_reveal(n as u64));
    assert_eq!(
        k.reveal_args(n as u64).map(|(a, _)| a),
        Some(args(&[
            "http",
            "show",
            "flows/executeFlow",
            "--entry",
            "nightly-sync",
            "--reveal"
        ]))
    );
    k.close_detail(n as u64);
    assert_eq!(
        k.nodes[of].item,
        Item::Request {
            path: "flows/executeFlow".into()
        }
    );
    let id = k.start_run(of, &waker()).unwrap();
    finished(&mut k, id);
    assert_eq!(
        calls_of(&f, ["http", "send"]).last().unwrap(),
        &args(&["http", "send", "flows/executeFlow", "-i", "--json"])
    );
    // Shift+Enter: Edit and send, filled from `http show --entry`; sent
    // with the flow and the edit; a masked value stays masked.
    assert_eq!(k.shift_enter(n as u64), Some(Op::EditSend(n)));
    assert_eq!(k.ctrl_shift_enter(n as u64), Some(Op::EditSend(n)));
    assert_eq!(k.shift_enter(id_of(saved)), Some(Op::EditSend(of)));
    k.begin_edit_send(n, &waker()).unwrap();
    drive_edit(&mut k, |k| {
        k.edit_form().unwrap().state != super::edit::EditState::Loading
    });
    assert!(calls(&f).contains(&args(&[
        "http",
        "show",
        "flows/executeFlow",
        "--entry",
        "nightly-sync",
        "--json"
    ])));
    let form = k.edit_form().unwrap();
    assert_eq!(form.title, "flows/executeFlow · flow nightly-sync");
    assert!(
        form.headers
            .iter()
            .any(|h| h.name == "X-Api-Key" && h.value == "********")
    );
    k.submit_edit_send(&waker()).unwrap();
    let id = drive_edit(&mut k, |_| false).expect("it went");
    let d = finished(&mut k, id);
    assert_eq!(
        d.title,
        "kludge http send flows/executeFlow --entry nightly-sync (as the flow has it: nothing changed)"
    );
    let (sent, patch) = f.inputs.lock().unwrap().last().cloned().unwrap();
    assert_eq!(
        sent[..9],
        args(&[
            "http",
            "send",
            "flows/executeFlow",
            "-i",
            "--json",
            "--entry",
            "nightly-sync",
            "--edit",
            "-"
        ])[..]
    );
    assert_eq!(patch, "{}");
    // Never `--reveal`.
    assert!(calls(&f).iter().flatten().all(|a| a != "--reveal"));
}

#[test]
fn ctrl_backspace_twice_deletes_a_flow_and_its_request_lists_them_again() {
    use crate::sources::env::KeyEditor;
    let (mut k, f) = fake_http();
    on_version(&mut k, &f, "kludge 8.1.0");
    let (at, rows) = execute_flows(&mut k);
    let id = id_of(&rows[1]);
    assert_eq!(
        k.delete_key(id, &waker()).as_deref(),
        Some("Ctrl+Backspace again within 3 s to delete flow nightly-sync")
    );
    assert!(
        !calls(&f)
            .iter()
            .any(|c| c.get(2).map(String::as_str) == Some("delete"))
    );
    assert_eq!(k.delete_key(id, &waker()).as_deref(), Some("deleting…"));
    assert_eq!(
        status_starting(&mut k, "deleted"),
        "deleted flow nightly-sync"
    );
    assert!(calls(&f).contains(&args(&[
        "http",
        "entries",
        "delete",
        "flows",
        "nightly-sync",
        "--json"
    ])));
    // The request lists its flows again (once).
    let before = entries_calls(&f).len();
    settle(&mut k, &at, "", |k| !loading(k, &at));
    assert!(entries_calls(&f).len() > before);
    // `As saved` is no flow: nothing to delete.
    assert_eq!(k.delete_key(id_of(&rows[0]), &waker()), None);
}

// ───────── 3.37.0: Flows, a section of its own (Kludge 8.9.0) ─────────

/// HTTP's Flows row.
const FLOWS_AT: usize = 5;

fn flows_calls(f: &Fake) -> Vec<Vec<String>> {
    calls(f)
        .into_iter()
        .filter(|c| c.len() >= 2 && c[..2] == ["http", "flows"])
        .collect()
}

/// Flows' level, listed (Kludge 8.9.0).
fn flows_section(k: &mut KludgeSource) -> Vec<Row> {
    settle(k, &[FLOWS_AT], "", |k| {
        !loading(k, &[FLOWS_AT]) && !k.rows_at(&[FLOWS_AT], 0, "").is_empty()
    });
    k.rows_at(&[FLOWS_AT], 0, "")
}

#[test]
fn the_flows_row_lists_every_collections_flows_with_their_id() {
    let (mut k, f) = fake_http();
    on_version(&mut k, &f, "kludge 8.9.0");
    let top = k.rows_at(&[], 0, "");
    assert_eq!(texts(&top)[FLOWS_AT], "Flows");
    let rows = flows_section(&mut k);
    assert_eq!(
        texts(&rows),
        ["5678 · flows · 5678", "nightly-sync · flows · 1234"]
    );
    // Both fill two requests: each is a level that asks which.
    for r in &rows {
        assert!(matches!(r, Row::Node { child: Some(_), .. }), "{r:?}");
        assert_eq!(hint_of(r), "fills 2: Enter asks which");
        assert_eq!(
            k.keys(r),
            ["Enter pick the request it fills", "Ctrl+Backspace delete"]
        );
    }
    assert_eq!(flows_calls(&f), [args(&["http", "flows", "--json"])]);
    // A flow that fills one request is that request with the flow.
    let one = super::flow_list_rows(
        r#"[{"name":"n1","collection":"cfaas","flowid":"abc","targets":["cfaas/executeflow"]},
            {"name":"n2","collection":"cfaas","flowid":null,"targets":[]}]"#,
    )
    .unwrap();
    assert_eq!(one[0].text, "n1 · cfaas · abc");
    assert_eq!(
        one[0].item,
        Item::Entry {
            collection: "cfaas".into(),
            path: "cfaas/executeflow".into(),
            name: "n1".into()
        }
    );
    assert!(matches!(one[0].kids, BuiltKids::Leaf));
    assert_eq!(one[1].text, "n2 · cfaas");
    assert_eq!(one[1].hint, "fills no request of its collection");
}

#[test]
fn enter_on_a_flow_with_two_targets_asks_which_then_edit_and_send_has_it_applied() {
    let (mut k, f) = fake_http();
    on_version(&mut k, &f, "kludge 8.9.0");
    let rows = flows_section(&mut k);
    let Action::Descend(c) = k.activate(&rows[1]) else {
        panic!("a flow with two targets opens a level: {:?}", rows[1])
    };
    let at = [FLOWS_AT, c];
    settle(&mut k, &at, "", |k| !loading(k, &at));
    let targets = k.rows_at(&at, 0, "");
    assert_eq!(texts(&targets), ["flows/executeFlow", "flows/previewFlow"]);
    assert_eq!(
        targets.iter().map(hint_of).collect::<Vec<_>>(),
        [
            "POST {{BASE}}/executeFlow/{{FLOW_ID}}",
            "GET {{BASE}}/previewFlow{{FLOW_ID}}"
        ]
    );
    assert!(flows_calls(&f).contains(&args(&[
        "http",
        "flows",
        "targets",
        "flows",
        "nightly-sync",
        "--json"
    ])));
    // A target: Enter opens Edit and send with the flow applied (`http
    // show <path> --entry <name>`); Ctrl+Enter sends with it.
    let n = id_of(&targets[0]) as usize;
    assert_eq!(
        k.nodes[n].item,
        Item::Entry {
            collection: "flows".into(),
            path: "flows/executeFlow".into(),
            name: "nightly-sync".into()
        }
    );
    assert_eq!(k.activate(&targets[0]), Action::Http(Op::EditSend(n)));
    assert_eq!(k.ctrl_enter(n as u64), Some(Op::Run(n)));
    k.begin_edit_send(n, &waker()).unwrap();
    drive_edit(&mut k, |k| {
        k.edit_form().unwrap().state != super::edit::EditState::Loading
    });
    assert!(calls(&f).contains(&args(&[
        "http",
        "show",
        "flows/executeFlow",
        "--entry",
        "nightly-sync",
        "--json"
    ])));
    let form = k.edit_form().unwrap();
    assert_eq!(form.title, "flows/executeFlow · flow nightly-sync");
    // The flow's body and headers in the form; its FLOWID goes with
    // `--entry` (Kludge applies the vars on the send).
    assert!(form.body.contains("full"), "{}", form.body);
    assert!(
        form.headers
            .iter()
            .any(|h| h.name == "X-Tenant" && h.value == "acme")
    );
    k.submit_edit_send(&waker()).unwrap();
    let id = drive_edit(&mut k, |_| false).expect("it went");
    finished(&mut k, id);
    let (sent, _) = f.inputs.lock().unwrap().last().cloned().unwrap();
    assert_eq!(
        sent[..9],
        args(&[
            "http",
            "send",
            "flows/executeFlow",
            "-i",
            "--json",
            "--entry",
            "nightly-sync",
            "--edit",
            "-"
        ])[..]
    );
    let id = k.start_run(n, &waker()).unwrap();
    finished(&mut k, id);
    assert_eq!(
        calls_of(&f, ["http", "send"]).last().unwrap(),
        &args(&[
            "http",
            "send",
            "flows/executeFlow",
            "-i",
            "--json",
            "--entry",
            "nightly-sync"
        ])
    );
}

#[test]
fn with_kludge_8_9_only_the_requests_a_flow_fills_are_levels_in_collections() {
    let (mut k, f) = fake_http();
    on_version(&mut k, &f, "kludge 8.9.0");
    let rows = flows_level(&mut k);
    assert_eq!(
        texts(&rows),
        ["POST executeFlow", "GET previewFlow", "GET listFlows"]
    );
    assert!(matches!(&rows[0], Row::Node { child: Some(_), tag, .. } if tag == "flows"));
    assert!(matches!(&rows[1], Row::Node { child: Some(_), tag, .. } if tag == "flows"));
    assert!(
        matches!(&rows[2], Row::Node { child: None, .. }),
        "listFlows has no flow: {:?}",
        rows[2]
    );
    // Which: `http flows --json`'s targets, once; no `http entries <c>`.
    assert_eq!(flows_calls(&f), [args(&["http", "flows", "--json"])]);
    assert!(entries_calls(&f).is_empty());
}

#[test]
fn a_flow_just_imported_is_where_the_panel_opens_in_flows() {
    let (mut k, f) = fake_http();
    on_version(&mut k, &f, "kludge 8.9.0");
    assert_eq!(k.flows_index(), Some(FLOWS_AT));
    k.jump_to_flow("flows".into(), "nightly-sync".into());
    // None while Flows is not listed; then Flows, the flow's row.
    assert_eq!(k.take_jump(), None);
    flows_section(&mut k);
    assert_eq!(k.take_jump(), Some((vec![FLOWS_AT], 1)));
    assert_eq!(k.take_jump(), None, "once");
    // An import (or a delete) lists Flows again.
    let before = flows_calls(&f).len();
    k.reload_http();
    flows_section(&mut k);
    assert_eq!(flows_calls(&f).len(), before + 1);
}

#[test]
fn ctrl_backspace_twice_on_a_flow_in_flows_deletes_it_with_http_flows_delete() {
    use crate::sources::env::KeyEditor;
    let (mut k, f) = fake_http();
    on_version(&mut k, &f, "kludge 8.9.0");
    let rows = flows_section(&mut k);
    let id = id_of(&rows[0]);
    assert_eq!(
        k.delete_key(id, &waker()).as_deref(),
        Some("Ctrl+Backspace again within 3 s to delete flow 5678")
    );
    assert_eq!(k.delete_key(id, &waker()).as_deref(), Some("deleting…"));
    assert_eq!(status_starting(&mut k, "deleted"), "deleted flow 5678");
    assert!(calls(&f).contains(&args(&[
        "http", "flows", "delete", "flows", "5678", "--json"
    ])));
    assert!(
        !calls(&f)
            .iter()
            .any(|c| c.len() > 2 && c[..3] == ["http", "entries", "delete"])
    );
    // Flows lists again.
    let before = flows_calls(&f).iter().filter(|c| c[2] == "--json").count();
    flows_section(&mut k);
    let after = flows_calls(&f).iter().filter(|c| c[2] == "--json").count();
    assert_eq!(after, before + 1);
}

#[test]
fn before_kludge_8_9_flows_says_what_it_needs_and_collections_are_as_before() {
    let (mut k, f) = fake_http();
    on_version(&mut k, &f, "kludge 8.1.0");
    assert_eq!(
        hint_of(&k.rows_at(&[], 0, "")[FLOWS_AT]),
        "Flows needs Kludge 8.9.0 (this is 8.1.0); a request's flows are under it in Collections"
    );
    settle(&mut k, &[FLOWS_AT], "", |_| true);
    let rows = k.rows_at(&[FLOWS_AT], 0, "");
    assert_eq!(
        texts(&rows),
        [
            "(Flows needs Kludge 8.9.0 (this is 8.1.0); a request's flows are under it in Collections)"
        ]
    );
    // Collections as 3.26.0: every request of a collection with flows is
    // a level, asked with `http entries`.
    let rows = flows_level(&mut k);
    assert!(
        rows.iter()
            .all(|r| matches!(r, Row::Node { child: Some(_), .. }))
    );
    assert!(flows_calls(&f).is_empty(), "no `http flows` before 8.9.0");
    assert_eq!(
        entries_calls(&f),
        [args(&["http", "entries", "flows", "--json"])]
    );
    // Not listed: an import's jump stays on the request (`form_imported`
    // asks `flows_ok` first).
    assert_eq!(k.flows_ok(), Some(false));
}

#[test]
fn export_needs_kludge_8_1_and_writes_a_free_name_in_downloads_never_forced() {
    let (mut k, f) = fake_http();
    on_version(&mut k, &f, "kludge 8.0.0");
    let top = k.rows_at(&[], 0, "");
    assert_eq!(texts(&top)[EXPORT_AT], "Export a collection…");
    assert_eq!(
        hint_of(&top[EXPORT_AT]),
        "Export needs Kludge 8.1.0 (this is 8.0.0)"
    );
    assert_eq!(k.activate(&top[EXPORT_AT]), Action::Descend(EXPORT_AT));
    settle(&mut k, &[EXPORT_AT], "", |_| true);
    assert_eq!(
        texts(&k.rows_at(&[EXPORT_AT], 0, "")),
        [dim("Export needs Kludge 8.1.0 (this is 8.0.0)")]
    );
    // 8.1.0: the collections, each Postman or curl (3.27.0: and Hurl,
    // which needs 8.2.0).
    k.version_asked = false;
    *f.version.lock().unwrap() = "kludge 8.1.0";
    settle(&mut k, &[], "", |k| k.version == Some((8, 1, 0)));
    assert_eq!(
        hint_of(&k.rows_at(&[], 0, "")[EXPORT_AT]),
        "Postman, curl or Hurl, into ~/Downloads"
    );
    let home = scratch_home("export");
    k.home = Some(home.clone());
    let copied = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let c2 = copied.clone();
    k.copier = std::sync::Arc::new(move |t: &str| {
        c2.lock().unwrap().push(t.to_string());
        Ok(())
    });
    settle(&mut k, &[EXPORT_AT], "", |k| !loading(k, &[EXPORT_AT]));
    let rows = k.rows_at(&[EXPORT_AT], 0, "");
    assert_eq!(texts(&rows)[FLOWS], "flows");
    let formats = k.rows_at(&[EXPORT_AT, FLOWS], 0, "");
    assert_eq!(
        texts(&formats),
        [
            "Postman",
            "curl",
            &dim("Hurl needs Kludge 8.2.0 (this is 8.1.0)")
        ]
    );
    assert_eq!(
        hint_of(&formats[0]),
        "~/Downloads/flows.postman_collection.json"
    );
    // flows.postman_collection.json is there already; Kludge says -2 is
    // too (another app took it after Pluck looked): -3, once.
    let dl = home.join("Downloads");
    std::fs::write(dl.join("flows.postman_collection.json"), "{}").unwrap();
    let two = dl.join("flows-2.postman_collection.json");
    f.export_taken
        .lock()
        .unwrap()
        .push(two.to_string_lossy().into_owned());
    let n = id_of(&formats[0]) as usize;
    assert_eq!(k.activate(&formats[0]), Action::Http(Op::Export(n)));
    assert_eq!(
        k.export(n, &waker()).as_deref(),
        Some("exporting flows (postman)…")
    );
    let three = dl.join("flows-3.postman_collection.json");
    let said = status_starting(&mut k, "exported");
    assert_eq!(
        said,
        format!(
            "exported 2 requests (2 entries) to {}; left out: API_KEY, OKTA_TOKEN (set them after importing) · path copied",
            three.display()
        )
    );
    assert_eq!(
        *copied.lock().unwrap(),
        [three.to_string_lossy().into_owned()]
    );
    let exports = calls_of(&f, ["http", "export"]);
    let out = |p: &Path| p.to_string_lossy().into_owned();
    assert_eq!(
        exports,
        [
            args(&[
                "http",
                "export",
                "flows",
                "--format",
                "postman",
                "--out",
                &out(&two),
                "--json"
            ]),
            args(&[
                "http",
                "export",
                "flows",
                "--format",
                "postman",
                "--out",
                &out(&three),
                "--json"
            ]),
        ]
    );
    assert!(exports.iter().flatten().all(|a| a != "--force"));
    assert_eq!(hint_of(&k.rows_at(&[EXPORT_AT, FLOWS], 0, "")[0]), said);
    // curl: `flows.sh`, free.
    let n = id_of(&formats[1]) as usize;
    k.export(n, &waker());
    let said = status_starting(&mut k, "exported");
    assert!(
        said.contains(&format!("to {}", dl.join("flows.sh").display())),
        "{said}"
    );
    assert_eq!(
        calls_of(&f, ["http", "export"]).last().unwrap()[..5],
        args(&["http", "export", "flows", "--format", "curl"])[..]
    );
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn hurl_needs_kludge_8_2_then_exports_to_a_free_hurl_name_like_the_others() {
    let (mut k, f) = fake_http();
    let home = scratch_home("export-hurl");
    k.home = Some(home.clone());
    k.copier = std::sync::Arc::new(|_: &str| Ok(()));
    // 8.1.0: Hurl is dim, says what it needs, and Enter runs nothing.
    on_version(&mut k, &f, "kludge 8.1.0");
    settle(&mut k, &[EXPORT_AT], "", |k| !loading(k, &[EXPORT_AT]));
    let formats = k.rows_at(&[EXPORT_AT, FLOWS], 0, "");
    let hurl = &formats[2];
    assert_eq!(
        texts(&formats)[2],
        dim("Hurl needs Kludge 8.2.0 (this is 8.1.0)")
    );
    assert!(k.keys(hurl).is_empty(), "no key offers it");
    let n = id_of(hurl) as usize;
    assert_eq!(k.activate(hurl), Action::Http(Op::Export(n)));
    assert_eq!(
        k.export(n, &waker()).as_deref(),
        Some("Hurl needs Kludge 8.2.0 (this is 8.1.0)")
    );
    // Postman and curl are as they were.
    assert_eq!(texts(&formats)[..2], ["Postman", "curl"]);
    assert_eq!(hint_of(&formats[1]), "~/Downloads/flows.sh");
    assert_eq!(k.keys(&formats[1]), ["Enter export it to ~/Downloads"]);
    std::thread::sleep(std::time::Duration::from_millis(20));
    assert!(calls_of(&f, ["http", "export"]).is_empty(), "nothing ran");
    // 8.2.0: a row like the others, `flows.hurl`.
    let (mut k, f) = fake_http();
    k.home = Some(home.clone());
    k.copier = std::sync::Arc::new(|_: &str| Ok(()));
    on_version(&mut k, &f, "kludge 8.2.0");
    settle(&mut k, &[EXPORT_AT], "", |k| !loading(k, &[EXPORT_AT]));
    let formats = k.rows_at(&[EXPORT_AT, FLOWS], 0, "");
    assert_eq!(texts(&formats), ["Postman", "curl", "Hurl"]);
    assert_eq!(hint_of(&formats[2]), "~/Downloads/flows.hurl");
    assert_eq!(k.keys(&formats[2]), ["Enter export it to ~/Downloads"]);
    assert_eq!(
        hint_of(&k.rows_at(&[EXPORT_AT], 0, "")[FLOWS]),
        "Postman, curl or Hurl"
    );
    // flows.hurl is there: flows-2.hurl, never over it, never --force.
    let dl = home.join("Downloads");
    std::fs::write(dl.join("flows.hurl"), "GET {{BASE}}/ping\n").unwrap();
    let n = id_of(&formats[2]) as usize;
    assert_eq!(
        k.export(n, &waker()).as_deref(),
        Some("exporting flows (hurl)…")
    );
    let said = status_starting(&mut k, "exported");
    let two = dl.join("flows-2.hurl");
    assert_eq!(
        said,
        format!(
            "exported 2 requests (2 entries) to {}; left out: API_KEY, OKTA_TOKEN (set them after importing) · path copied",
            two.display()
        )
    );
    assert_eq!(
        calls_of(&f, ["http", "export"]),
        [args(&[
            "http",
            "export",
            "flows",
            "--format",
            "hurl",
            "--out",
            &two.to_string_lossy(),
            "--json"
        ])]
    );
    assert_eq!(
        std::fs::read_to_string(dl.join("flows.hurl")).unwrap(),
        "GET {{BASE}}/ping\n",
        "the file that was there is untouched"
    );
    let _ = std::fs::remove_dir_all(&home);
}

/// A curl of the `flows` collection's executeFlow (a captured FLOW_ID).
const EXEC_CURL: &str = "curl -X POST https://flows.example.test/executeFlow/9012 \
    -H 'Authorization: Bearer fake-token-8101' -H 'X-Tenant: acme' -d '{\"mode\":\"delta\"}'";

fn dry_runs(f: &Fake) -> Vec<Vec<String>> {
    f.inputs
        .lock()
        .unwrap()
        .iter()
        .filter(|(a, _)| a.contains(&"--dry-run".to_string()))
        .map(|(a, _)| a.clone())
        .collect()
}

#[test]
fn a_curl_that_matches_a_request_asks_for_the_flow_name_and_replaces_on_a_second_press() {
    let (mut k, f) = fake_http();
    on_version(&mut k, &f, "kludge 8.1.0");
    open_form(&mut k, Some(EXEC_CURL), "flows");
    // The dry run names the collection, never `--entry`.
    assert_eq!(
        dry_runs(&f).last().unwrap(),
        &args(&[
            "http",
            "import",
            "--curl",
            "-",
            "--collection",
            "flows",
            "--dry-run",
            "--json"
        ])
    );
    let form = k.form().unwrap();
    assert!(form.is_flow());
    assert_eq!(form.fields(), form::Field::FLOW);
    assert_eq!(form.flow, "9012", "Kludge's name: the first value captured");
    let form::Preview::Ready(p) = &form.preview else {
        panic!("{:?}", form.preview)
    };
    assert_eq!(p.matched.as_deref(), Some("flows/executeFlow"));
    assert_eq!(p.vars.get("FLOW_ID").map(String::as_str), Some("9012"));
    assert_eq!(p.headers[0].key, "X-Tenant");
    assert_eq!(p.dropped, ["Authorization", "Cookie", "Content-Length"]);
    // Taken: Kludge's line under the name; Ctrl+Enter again replaces.
    k.submit_form(&waker()).unwrap();
    assert!(imported_soon(&mut k).is_none());
    let form = k.form().unwrap();
    assert_eq!(
        form.refusal(About::Flow),
        Some("kludge: http import: entry `9012` exists in flows (--replace overwrites)")
    );
    assert!(form.offers_replace());
    k.submit_form(&waker()).unwrap();
    let imp = imported_soon(&mut k).expect("replaced");
    assert!(imp.is_flow());
    assert_eq!(imp.flow_line(), "replaced flow 9012 on executeFlow");
    let runs = form_imports(&f);
    assert_eq!(
        runs.iter().map(|(a, _)| a.clone()).collect::<Vec<_>>(),
        [
            args(&[
                "http",
                "import",
                "--curl",
                "-",
                "--collection",
                "flows",
                "--entry",
                "9012",
                "--json"
            ]),
            args(&[
                "http",
                "import",
                "--curl",
                "-",
                "--collection",
                "flows",
                "--entry",
                "9012",
                "--json",
                "--replace"
            ]),
        ]
    );
    assert!(
        runs.iter().all(|(_, cmd)| cmd == EXEC_CURL),
        "the curl on stdin"
    );
    // Or another name: `added flow <name> to <request>`.
    open_form(&mut k, Some(EXEC_CURL), "flows");
    k.submit_form(&waker()).unwrap();
    assert!(imported_soon(&mut k).is_none());
    let fm = k.form_mut().unwrap();
    fm.flow = "nightly".into();
    fm.edited(form::Field::Flow);
    assert!(
        !k.form().unwrap().offers_replace(),
        "a new name, no replace"
    );
    k.submit_form(&waker()).unwrap();
    let imp = imported_soon(&mut k).expect("added");
    assert_eq!(imp.flow_line(), "added flow nightly to executeFlow");
    assert_eq!(imp.matched.as_deref(), Some("flows/executeFlow"));
}

#[test]
fn a_match_that_captures_nothing_asks_for_a_name_and_no_match_imports_a_request() {
    let (mut k, f) = fake_http();
    on_version(&mut k, &f, "kludge 8.1.0");
    open_form(
        &mut k,
        Some("curl https://flows.example.test/listFlows"),
        "flows",
    );
    let form = k.form().unwrap();
    assert!(form.is_flow());
    assert_eq!(form.flow, "", "entry null: an empty field");
    assert_eq!(k.submit_form(&waker()), Err(form::Field::Flow));
    assert_eq!(
        k.form().unwrap().refusal(About::Flow),
        Some("name the flow")
    );
    assert!(form_imports(&f).is_empty(), "nothing ran");
    let fm = k.form_mut().unwrap();
    fm.flow = "all".into();
    fm.edited(form::Field::Flow);
    k.submit_form(&waker()).unwrap();
    let imp = imported_soon(&mut k).expect("added");
    assert_eq!(imp.flow_line(), "added flow all to listFlows");
    assert_eq!(
        form_imports(&f).last().unwrap().0,
        args(&[
            "http",
            "import",
            "--curl",
            "-",
            "--collection",
            "flows",
            "--entry",
            "all",
            "--json"
        ])
    );
    // No match: `kind: request`, imported as before (`--name`).
    open_form(
        &mut k,
        Some("curl https://flows.example.test/health"),
        "flows",
    );
    let form = k.form().unwrap();
    assert!(!form.is_flow());
    assert_eq!(form.fields(), form::Field::REQUEST);
    assert_eq!(form.name, "GET /health");
    k.submit_form(&waker()).unwrap();
    let imp = imported_soon(&mut k).expect("imported");
    assert!(!imp.is_flow());
    assert_eq!(imp.path, "flows/GET /health");
    assert!(
        !form_imports(&f)
            .last()
            .unwrap()
            .0
            .contains(&"--entry".to_string())
    );
}

#[test]
fn before_kludge_8_1_the_curl_form_is_as_before() {
    let (mut k, f) = fake_http();
    on_version(&mut k, &f, "kludge 8.0.0");
    open_form(&mut k, Some(EXEC_CURL), "flows");
    assert_eq!(
        dry_runs(&f).last().unwrap(),
        &args(&["http", "import", "--curl", "-", "--dry-run", "--json"])
    );
    let form = k.form().unwrap();
    assert!(!form.is_flow());
    assert_eq!(form.fields(), form::Field::REQUEST);
}

/// 3.28.0 (Kludge 8.3.1): credentials are never imported; `dropped`
/// names them first and the form's line says the presets supply them.
#[test]
fn left_out_names_what_kludge_dropped_and_that_the_presets_supply_a_credential() {
    let request = crate::sources::kludge::parse::curl_preview(include_str!(
        "../testdata/kludge-8.3.1-spec-import-dropped.json"
    ))
    .unwrap();
    assert_eq!(request.dropped, ["Authorization"]);
    assert_eq!(request.auth, None);
    let entry = crate::sources::kludge::parse::curl_preview(include_str!(
        "../testdata/kludge-8.3.1-spec-import-dropped-entry.json"
    ))
    .unwrap();
    assert!(entry.is_flow());
    assert_eq!(entry.dropped, ["Authorization", "X-Tenant"]);
    let v = |d: &[&str]| d.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert_eq!(
        form::left_out(&request.dropped).as_deref(),
        Some("Left out: Authorization (your presets supply it)")
    );
    assert_eq!(
        form::left_out(&entry.dropped).as_deref(),
        Some("Left out: Authorization, X-Tenant (your presets supply Authorization)")
    );
    assert_eq!(
        form::left_out(&v(&["Cookie"])).as_deref(),
        Some("Left out: Cookie")
    );
    assert_eq!(
        form::left_out(&v(&["Cookie", "X-Tenant"])).as_deref(),
        Some("Left out: Cookie, X-Tenant")
    );
    assert_eq!(
        form::left_out(&v(&["authorization", "Proxy-Authorization"])).as_deref(),
        Some("Left out: authorization, Proxy-Authorization (your presets supply them)")
    );
    assert_eq!(form::left_out(&[]), None);
}

// ───────── 3.31.0: a provider opens editable; Ctrl+s saves its body ─────────

use super::edit::{EMPTY_BODY, EditState};

/// Providers' level on the fake Kludge `version`, with a runprovider
/// request: the source, the fake, and provider-001's row.
fn providers_on(version: &'static str) -> (KludgeSource, std::sync::Arc<Fake>, Row) {
    let (mut k, f) = fake_http();
    *f.version.lock().unwrap() = version;
    runprovider(&f, "providers");
    settle(&mut k, &[4], "", |k| {
        !loading(k, &[4]) && k.runprovider_candidates().is_some() && k.version.is_some()
    });
    let row = k.rows_at(&[4], 0, "001").remove(0);
    (k, f, row)
}

/// Enter on `row` (a provider), then its form until it is filled.
fn provider_form(k: &mut KludgeSource, row: &Row) -> usize {
    let Action::Http(Op::EditSend(n)) = k.activate(row) else {
        panic!("Enter on a provider opens the form")
    };
    k.begin_edit_send(n, &waker()).unwrap();
    drive_edit(k, |k| k.edit_form().unwrap().state != EditState::Loading);
    n
}

/// Drive the form until a save is no longer on its way.
fn drive_save(k: &mut KludgeSource) {
    drive_edit(k, |k| {
        k.edit_form()
            .and_then(|f| f.provider.as_ref())
            .is_none_or(|p| p.saving.is_none())
    });
}

fn save_calls(f: &Fake) -> Vec<Vec<String>> {
    calls(f)
        .into_iter()
        .filter(|c| c.len() >= 3 && c[..3] == ["http", "providers", "save"])
        .collect()
}

fn provider_line(k: &KludgeSource) -> Option<String> {
    k.edit_form()?.provider.as_ref()?.line.clone()
}

/// "if i load a provider and edit it" (the user, 2026-11-16): Enter on a
/// provider opens the runprovider request with its body; Ctrl+Enter left
/// alone sends `{}` with `--provider`, once; a changed body sends only
/// `body`; sending never saves; Ctrl+Enter on the row still sends at once.
#[test]
fn enter_on_a_provider_opens_its_body_editable_and_ctrl_enter_sends_only_what_changed() {
    let (mut k, f, row) = providers_on("kludge 8.4.0");
    assert_eq!(
        k.keys(&row),
        ["Enter open (edit before sending)", "Ctrl+Enter send"]
    );
    let n = provider_form(&mut k, &row);
    let form = k.edit_form().unwrap();
    assert!(form.is_provider());
    assert_eq!(form.node, n);
    assert_eq!(form.title, "provider-001 · body from the schema");
    assert!(form.body.starts_with("{\n  \"input\": {"), "{}", form.body);
    assert_eq!(form.headers[0].name, "X-Keep", "the runprovider request's");
    assert_eq!(form.orig.body_kind, "json", "Kludge's fill makes it JSON");
    assert!(calls(&f).contains(&args(&["http", "show", "providers/runprovider", "--json"])));
    assert!(calls(&f).contains(&args(&[
        "http",
        "providers",
        "show",
        "provider-001",
        "--json"
    ])));
    // Left alone: `{}`, once, with --provider.
    k.submit_edit_send(&waker()).unwrap();
    let id = drive_edit(&mut k, |_| false).expect("it went");
    let d = finished(&mut k, id);
    assert_eq!(
        d.title,
        "provider provider-001: kludge http send providers/runprovider (as filled: nothing changed)"
    );
    let sends: Vec<(Vec<String>, String)> = f
        .inputs
        .lock()
        .unwrap()
        .iter()
        .filter(|(a, _)| a.starts_with(&args(&["http", "send"])))
        .cloned()
        .collect();
    assert_eq!(sends.len(), 1);
    assert_eq!(
        sends[0].0,
        args(&[
            "http",
            "send",
            "providers/runprovider",
            "-i",
            "--json",
            "--provider",
            "provider-001",
            "--edit",
            "-"
        ])
    );
    assert_eq!(sends[0].1, "{}");
    // A changed body: only `body` goes (its kind is Kludge's, JSON).
    provider_form(&mut k, &row);
    k.edit_form_mut().unwrap().body = "{\"providername\": \"provider-001\", \"x\": 1}".into();
    k.submit_edit_send(&waker()).unwrap();
    let id = drive_edit(&mut k, |_| false).expect("it went");
    finished(&mut k, id);
    assert_eq!(
        f.inputs.lock().unwrap().last().unwrap().1,
        r#"{"body":"{\"providername\": \"provider-001\", \"x\": 1}"}"#
    );
    // Sending never saves.
    assert!(save_calls(&f).is_empty());
    // Ctrl+Enter on the row still sends at once.
    assert_eq!(
        k.ctrl_enter(id_of(&row)),
        Some(Op::Run(id_of(&row) as usize))
    );
}

/// Ctrl+s on a body from the schema saves it at once (`providers save
/// <name> -`, the body on stdin only); the title then reads from the
/// saved entry and Providers lists again. Over a saved entry the first
/// Ctrl+s asks, Esc keeps it, a second Ctrl+s replaces it.
#[test]
fn ctrl_s_saves_the_body_on_stdin_and_asks_before_replacing_a_saved_entry() {
    let (mut k, f, row) = providers_on("kludge 8.4.0");
    provider_form(&mut k, &row);
    let typed = "{\"providername\": \"provider-001\", \"edited\": true}";
    k.edit_form_mut().unwrap().body = typed.into();
    assert_eq!(k.save_provider(&waker()), Ok("saving…".into()));
    drive_save(&mut k);
    assert_eq!(
        save_calls(&f),
        [args(&[
            "http",
            "providers",
            "save",
            "provider-001",
            "-",
            "--json"
        ])],
        "once"
    );
    let (_, sent) = f
        .inputs
        .lock()
        .unwrap()
        .iter()
        .find(|(a, _)| a.contains(&"save".to_string()))
        .cloned()
        .unwrap();
    assert_eq!(sent, typed, "the body on stdin");
    assert!(
        calls(&f).iter().flatten().all(|a| !a.contains("edited")),
        "never in argv"
    );
    let form = k.edit_form().unwrap();
    assert_eq!(form.title, "provider-001 · body from the saved entry");
    assert_eq!(
        provider_line(&k).as_deref(),
        Some(
            format!(
                "saved the body as the entry for provider-001 ({} bytes)",
                typed.len()
            )
            .as_str()
        )
    );
    assert!(form.error.is_none());
    // Kludge fills what was saved now: left alone, the send is `{}`.
    assert_eq!(k.edit_form().unwrap().patch().as_deref(), Ok("{}"));
    // Providers lists again (the saved marker).
    let providers = k.find(&Item::Providers).unwrap();
    assert!(matches!(
        k.nodes[providers].kids,
        Kids::Lazy(Load::Idle | Load::Loading)
    ));
    settle(&mut k, &[4], "", |k| !loading(k, &[4]));
    let listed = k.rows_at(&[4], 0, "001");
    assert_eq!(hint_of(&listed[0]), "saved entry");
    let row = listed[0].clone();
    // Now over a saved entry: it opens from it, and Ctrl+s asks first.
    k.close_edit_form();
    provider_form(&mut k, &row);
    assert_eq!(
        k.edit_form().unwrap().title,
        "provider-001 · body from the saved entry"
    );
    assert_eq!(
        k.edit_form().unwrap().body,
        "{\n  \"providername\": \"provider-001\",\n  \"edited\": true\n}"
    );
    k.edit_form_mut().unwrap().body = "{\"v\": 2}".into();
    let q = "Ctrl+s again replaces the saved entry for provider-001 · Esc keeps it";
    assert_eq!(k.save_provider(&waker()), Ok(q.into()));
    assert_eq!(provider_line(&k).as_deref(), Some(q));
    assert_eq!(save_calls(&f).len(), 1, "asking runs nothing");
    // Esc keeps it: nothing saved, the form stays.
    assert!(k.keep_provider_entry());
    assert_eq!(
        provider_line(&k).as_deref(),
        Some("kept the saved entry for provider-001")
    );
    assert!(
        !k.keep_provider_entry(),
        "nothing asked now: Esc closes the form"
    );
    assert_eq!(save_calls(&f).len(), 1);
    // Asked again, a second Ctrl+s replaces it.
    assert_eq!(k.save_provider(&waker()), Ok(q.into()));
    assert_eq!(k.save_provider(&waker()), Ok("saving…".into()));
    drive_save(&mut k);
    assert_eq!(save_calls(&f).len(), 2);
    assert_eq!(f.inputs.lock().unwrap().last().unwrap().1, "{\"v\": 2}");
    assert_eq!(
        provider_line(&k).as_deref(),
        Some("replaced the saved entry for provider-001 (8 bytes)")
    );
    // Left as Kludge gave it, the body saved is Kludge's own (not the
    // form's pretty copy).
    k.close_edit_form();
    let (mut k, f, row) = providers_on("kludge 8.4.0");
    provider_form(&mut k, &row);
    k.save_provider(&waker()).unwrap();
    drive_save(&mut k);
    let shown: serde_json::Value = serde_json::from_str(include_str!(
        "../testdata/kludge-7.2-http-providers-show.json"
    ))
    .unwrap();
    assert_eq!(
        f.inputs.lock().unwrap().last().unwrap().1,
        shown["body"].as_str().unwrap()
    );
}

/// Only the body is saved: a changed header or URL stays for the send,
/// and the line says so. Kludge's refusal shows under the form, which
/// stays; an empty body is refused before Kludge.
#[test]
fn ctrl_s_saves_only_the_body_and_kludges_error_shows_under_the_form() {
    let (mut k, f, row) = providers_on("kludge 8.4.0");
    provider_form(&mut k, &row);
    {
        let form = k.edit_form_mut().unwrap();
        form.headers[0].value = "k2".into();
        form.url = "{{BASE}}/runprovider/v2".into();
        form.body = "{\"a\": 1}".into();
    }
    k.save_provider(&waker()).unwrap();
    drive_save(&mut k);
    assert_eq!(f.inputs.lock().unwrap().last().unwrap().1, "{\"a\": 1}");
    assert_eq!(
        provider_line(&k).as_deref(),
        Some("saved the body; header and URL changes are not saved")
    );
    // The header and URL are still changed for the send.
    let patch = k.edit_form().unwrap().patch().unwrap();
    assert!(
        patch.contains("\"X-Keep\":\"k2\"") && patch.contains("runprovider/v2"),
        "{patch}"
    );
    assert!(
        !patch.contains("\"body\""),
        "the body is the saved one: {patch}"
    );
    // Kludge refuses (exit 1): its line under the form, which stays.
    f.refuse_save.store(true, Ordering::Relaxed);
    k.close_edit_form();
    let (mut k, f, row) = providers_on("kludge 8.4.0");
    f.refuse_save.store(true, Ordering::Relaxed);
    provider_form(&mut k, &row);
    k.save_provider(&waker()).unwrap();
    drive_save(&mut k);
    let form = k.edit_form().expect("the form stays");
    assert_eq!(form.state, EditState::Ready);
    assert_eq!(
        form.error,
        Some((
            None,
            "http providers: provider provider-001: not a provider".into()
        ))
    );
    assert_eq!(
        form.title, "provider-001 · body from the schema",
        "nothing saved"
    );
    // An empty body: said under the body, nothing runs.
    let before = save_calls(&f).len();
    k.edit_form_mut().unwrap().body = "  ".into();
    assert_eq!(k.save_provider(&waker()), Err(EMPTY_BODY.into()));
    assert_eq!(save_calls(&f).len(), before);
}

/// Before Kludge 8.4.0 the form opens and sends, but Ctrl+s runs nothing
/// and says what it needs; before 7.3.0 Enter is the body, as before. No
/// runprovider request: Enter says so.
#[test]
fn saving_needs_kludge_8_4_and_enter_needs_a_runprovider_request() {
    let (mut k, f, row) = providers_on("kludge 8.3.1");
    provider_form(&mut k, &row);
    let why = "saving a provider needs Kludge 8.4.0 (this is 8.3.1)";
    assert_eq!(
        k.edit_form()
            .unwrap()
            .provider
            .as_ref()
            .unwrap()
            .save_refused
            .as_deref(),
        Some(why)
    );
    assert_eq!(k.save_provider(&waker()), Err(why.into()));
    assert_eq!(k.edit_form().unwrap().error, Some((None, why.into())));
    assert!(save_calls(&f).is_empty());
    k.submit_edit_send(&waker()).unwrap();
    assert!(drive_edit(&mut k, |_| false).is_some(), "it still sends");
    // 7.2.0: Enter is the body Kludge would fill (the read view).
    let (k, _, row) = providers_on(":(){:k|:l|:u|:d|:g|:e&};: 7.2.0");
    assert_eq!(k.keys(&row), ["Enter body", "Ctrl+Enter send"]);
    assert_eq!(k.activate(&row), Action::Detail(id_of(&row)));
    // No runprovider request: Enter says Kludge's words; no form.
    let (mut k, f) = fake_http();
    *f.version.lock().unwrap() = "kludge 8.4.0";
    settle(&mut k, &[4], "", |k| {
        !loading(k, &[4]) && k.runprovider_candidates().is_some() && k.version.is_some()
    });
    let row = k.rows_at(&[4], 0, "001").remove(0);
    let Action::Http(Op::EditSend(n)) = k.activate(&row) else {
        panic!()
    };
    assert_eq!(
        k.begin_edit_send(n, &waker()),
        Err(super::NO_RUNPROVIDER.into())
    );
    assert!(k.edit_form().is_none());
}

#[test]
fn the_save_answer_and_the_words_follow_kludges_contract() {
    use super::edit::{ProviderSaved, provider_saved, provider_title, saved_line};
    let s = provider_saved(include_str!(
        "../testdata/kludge-8.4-http-providers-save.json"
    ))
    .unwrap();
    assert_eq!(
        s,
        ProviderSaved {
            name: "provider-001".into(),
            replaced: false,
            bytes: 96
        }
    );
    assert_eq!(
        saved_line(&s, &[]),
        "saved the body as the entry for provider-001 (96 bytes)"
    );
    assert_eq!(
        saved_line(&s, &["auth", "method", "header"]),
        "saved the body; auth, method and header changes are not saved"
    );
    assert_eq!(
        provider_title("p", Some("saved")),
        "p · body from the saved entry"
    );
    assert_eq!(
        provider_title("p", Some("sample")),
        "p · body from the sample"
    );
    assert_eq!(provider_title("p", None), "p");
}

// ───────── 3.33.1: the import the user saw ─────────

/// "the import still did not work" (the user, `cfaas` chosen): the form
/// opened before `kludge --version` answered took Kludge for one without
/// flows and imported a request. It now waits for the version, and only
/// then previews with the collection and adds a flow.
#[test]
fn the_form_waits_for_kludges_version_before_it_decides_a_curl_is_not_a_flow() {
    let (mut k, f) = fake_http();
    *f.version.lock().unwrap() = "kludge 8.1.0";
    flows_collection(&f);
    // The version asked and not answered yet, as when Import curl is
    // opened straight from the panel.
    k.version_asked = true;
    k.version_wait = true;
    let w = waker();
    k.open_form(Some(EXEC_CURL.to_string()), "flows", &w);
    for _ in 0..20 {
        k.drive_form(&w);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(k.form().unwrap().preview, form::Preview::Waiting);
    assert!(dry_runs(&f).is_empty(), "no dry run before the version");
    assert_eq!(k.submit_form(&w), Err(form::Field::Curl));
    assert_eq!(
        k.form().unwrap().refusal(About::Curl),
        Some("asking Kludge what it takes; Ctrl+Enter again")
    );
    assert!(form_imports(&f).is_empty(), "nothing imported meanwhile");
    // The version comes: the dry run names the collection, the curl is a
    // flow, and Ctrl+Enter adds it.
    k.set_version((8, 1, 0));
    k.version_wait = false;
    open_form(&mut k, Some(EXEC_CURL), "flows");
    assert_eq!(
        dry_runs(&f).last().unwrap(),
        &args(&[
            "http",
            "import",
            "--curl",
            "-",
            "--collection",
            "flows",
            "--dry-run",
            "--json"
        ])
    );
    assert!(k.form().unwrap().is_flow());
}

/// Ctrl+Enter while `kludge --version` has not answered imports nothing,
/// even once `--help` has: the curl may be a flow.
#[test]
fn ctrl_enter_before_the_version_answers_imports_nothing() {
    let (mut k, f) = fake_http();
    *f.version.lock().unwrap() = "kludge 8.1.0";
    flows_collection(&f);
    let (go, wait) = std::sync::mpsc::channel::<()>();
    *f.version_hold.lock().unwrap() = Some(wait);
    let w = waker();
    k.open_form(Some(EXEC_CURL.to_string()), "flows", &w);
    let t = Instant::now();
    while k.import_support() == Some(form::Support::Asking) && t.elapsed() < Duration::from_secs(2)
    {
        k.drive_form(&w);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(matches!(
        k.import_support(),
        Some(form::Support::Newer { .. })
    ));
    assert_eq!(k.version_known(), None, "still held");
    assert_eq!(k.submit_form(&w), Err(form::Field::Curl));
    assert_eq!(
        k.form().unwrap().refusal(About::Curl),
        Some("asking Kludge what it takes; Ctrl+Enter again")
    );
    assert!(form_imports(&f).is_empty(), "no request made meanwhile");
    assert!(dry_runs(&f).is_empty(), "no dry run without the collection");
    go.send(()).unwrap();
    let t = Instant::now();
    while !k.form().unwrap().is_flow() && t.elapsed() < Duration::from_secs(2) {
        k.drive_form(&w);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(k.form().unwrap().is_flow());
}

/// Opening the form asks the version itself: no visit to HTTP first.
#[test]
fn opening_the_form_asks_kludges_version_and_a_matching_curl_becomes_a_flow() {
    let (mut k, f) = fake_http();
    *f.version.lock().unwrap() = "kludge 8.1.0";
    flows_collection(&f);
    assert_eq!(k.version_known(), None);
    let t = Instant::now();
    open_form(&mut k, Some(EXEC_CURL), "flows");
    while !k.form().unwrap().is_flow() && t.elapsed() < Duration::from_secs(2) {
        k.drive_form(&waker());
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(k.version_known(), Some((8, 1, 0)));
    assert!(
        k.form().unwrap().is_flow(),
        "{:?}",
        k.form().unwrap().preview
    );
    k.submit_form(&waker()).unwrap();
    imported_soon(&mut k);
    let runs = form_imports(&f);
    assert!(
        runs.iter().all(|(a, _)| a.contains(&"--entry".to_string())),
        "a flow, never a request: {runs:?}"
    );
}

/// Ctrl+Enter right after the collection changed waits for that
/// collection's dry run: neither the old answer nor a request.
#[test]
fn ctrl_enter_waits_for_the_dry_run_of_the_collection_typed() {
    let (mut k, f) = fake_http();
    on_version(&mut k, &f, "kludge 8.1.0");
    open_form(&mut k, Some(EXEC_CURL), "flows");
    assert!(k.form().unwrap().is_flow());
    let fm = k.form_mut().unwrap();
    fm.collection = "shop".into();
    fm.edited(form::Field::Collection);
    assert_eq!(k.submit_form(&waker()), Err(form::Field::Curl));
    assert_eq!(
        k.form().unwrap().refusal(About::Curl),
        Some("checking whether it is a flow; Ctrl+Enter again")
    );
    assert!(form_imports(&f).is_empty());
}

/// The user's curls in the shape they were pasted (`--request`, `--url`,
/// a line per header, a multi-line body); every value made up.
const LIVE_EXEC_CURL: &str = "curl --request POST \\
  --url http://localhost:8002/api/v1/executeFlow/aaaa1111bbbb2222cccc3333_dddd4444eeee5555ffff6666 \\
  --header 'Authorization: Bearer fake-live-1' \\
  --header 'Content-Type: application/json' \\
  --data '{
  \"__cfaas__\": {\"id\": \"\", \"forceNewCfaasId\": true, \"persistState\": false}
}'";
const LIVE_PREVIEW_CURL: &str = "curl --request POST \\
  --url https://cfaas-dev.example.test/api/v1/previewWorkflow/1111aaaa2222bbbb3333cccc_4444dddd5555eeee6666ffff \\
  --header 'Authorization: Bearer fake-live-2' \\
  --header 'Content-Type: application/json' \\
  --header 'appid: AP000000' \\
  --header 'workplaceAccountId: {\"employer\":\"000000001\"}' \\
  --data '{
  \"employerId\": \"000000001\",
  \"benefit\": [\"MP\", \"SL\"]
}'";

/// 3.33.1, the real Kludge (`scripts/live-kludge-flows.sh` builds one on a
/// scratch store and sets PLUCK_LIVE_KLUDGE): the user's steps. Import
/// curl opened straight away, `cfaas` named, each curl Ctrl+Entered;
/// then Collections › cfaas › each request lists both flows (the user,
/// asked: "Under both requests"), and each flow as sent has its FLOWID,
/// headers and body.
#[test]
#[ignore]
fn live_flows_on_a_scratch_kludge() {
    let Some(bin) = std::env::var_os("PLUCK_LIVE_KLUDGE") else {
        eprintln!("skipped: run scripts/live-kludge-flows.sh");
        return;
    };
    let bin = std::path::PathBuf::from(bin);
    let runner = std::sync::Arc::new(crate::sources::cli::Bin(bin.clone()));
    let mut k = crate::sources::http::with_runner(runner, bin);
    let w = waker();
    let soon = |k: &mut KludgeSource, done: &dyn Fn(&KludgeSource) -> bool| {
        let t = Instant::now();
        while !done(k) && t.elapsed() < Duration::from_secs(20) {
            k.drive_form(&waker());
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    for (curl, request, flow) in [
        (
            LIVE_EXEC_CURL,
            "cfaas/executeflow",
            "aaaa1111bbbb2222cccc3333_dddd4444eeee5555ffff6666",
        ),
        (
            LIVE_PREVIEW_CURL,
            "cfaas/previewWorkflow",
            "1111aaaa2222bbbb3333cccc_4444dddd5555eeee6666ffff",
        ),
    ] {
        k.open_form(Some(curl.to_string()), "cfaas", &w);
        soon(&mut k, &|k| k.form().is_some_and(|f| f.is_flow()));
        let f = k.form().unwrap();
        assert!(f.is_flow(), "{request}: {:?}", f.preview);
        assert_eq!(f.flow, flow, "Kludge's name: the FLOWID");
        k.submit_form(&w).unwrap();
        let t = Instant::now();
        let imp = loop {
            k.drive_form(&w);
            if let Some(i) = k.take_imported() {
                break i;
            }
            assert!(t.elapsed() < Duration::from_secs(20), "no answer");
            std::thread::sleep(Duration::from_millis(20));
        };
        assert!(imp.is_flow(), "{imp:?}");
        assert_eq!(imp.matched.as_deref(), Some(request));
        k.close_form();
    }
    // Collections › cfaas: each request lists both flows.
    let wait = |k: &mut KludgeSource, at: &[usize]| {
        let t = Instant::now();
        loop {
            k.visit(at, "", &waker());
            std::thread::sleep(Duration::from_millis(50));
            let rows = k.rows_at(at, 0, "");
            if (!loading(k, at) && !rows.is_empty() && t.elapsed() > Duration::from_millis(500))
                || t.elapsed() > Duration::from_secs(20)
            {
                return rows;
            }
        }
    };
    k.reload_http();
    let rows = wait(&mut k, &[COLLECTIONS]);
    let i = texts(&rows).iter().position(|t| t == "cfaas").unwrap();
    let Action::Descend(c) = k.activate(&rows[i]) else {
        panic!("{:?}", rows[i])
    };
    let at = [COLLECTIONS, c];
    let rows = wait(&mut k, &at);
    for (name, flow, has) in [
        (
            "POST executeflow",
            "aaaa1111bbbb2222cccc3333_dddd4444eeee5555ffff6666",
            "forceNewCfaasId",
        ),
        (
            "POST previewWorkflow",
            "1111aaaa2222bbbb3333cccc_4444dddd5555eeee6666ffff",
            "appid: AP000000",
        ),
    ] {
        let i = texts(&rows).iter().position(|t| t == name).unwrap();
        let Action::Descend(c) = k.activate(&rows[i]) else {
            panic!("{name} opens its flows: {:?}", rows[i])
        };
        let flows = wait(&mut k, &[at[0], at[1], c]);
        let mut got = texts(&flows);
        got.sort();
        assert_eq!(
            got,
            [
                "1111aaaa2222bbbb3333cccc_4444dddd5555eeee6666ffff",
                "As saved",
                "aaaa1111bbbb2222cccc3333_dddd4444eeee5555ffff6666"
            ],
            "{name}"
        );
        let at_flow = texts(&flows).iter().position(|t| t == flow).unwrap();
        let n = id_of(&flows[at_flow]);
        k.open_detail(n, &w);
        let Body::Text { text, .. } = loaded(&mut k, n).body else {
            panic!("{name}: the flow as sent")
        };
        assert!(
            text.contains(&format!("/{flow}")),
            "{name}: FLOWID in the URL: {text}"
        );
        assert!(text.contains(has), "{name}: {has}: {text}");
        assert!(
            !text.contains("fake-live"),
            "{name}: never the curl's token: {text}"
        );
    }
    // 3.37.0 (Kludge 8.9.0): HTTP › Flows lists both, each filling both
    // requests; a flow's level asks which.
    if k.flows_ok() != Some(true) {
        eprintln!("this Kludge has no Flows section: the Flows half is skipped");
        return;
    }
    let rows = wait(&mut k, &[FLOWS_AT]);
    let mut got = texts(&rows);
    got.sort();
    assert_eq!(
        got,
        [
            "1111aaaa2222bbbb3333cccc_4444dddd5555eeee6666ffff · cfaas · 1111aaaa2222bbbb3333cccc_4444dddd5555eeee6666ffff",
            "aaaa1111bbbb2222cccc3333_dddd4444eeee5555ffff6666 · cfaas · aaaa1111bbbb2222cccc3333_dddd4444eeee5555ffff6666"
        ]
    );
    let Action::Descend(c) = k.activate(&rows[0]) else {
        panic!("two targets: a level {:?}", rows[0])
    };
    let targets = wait(&mut k, &[FLOWS_AT, c]);
    assert_eq!(
        texts(&targets),
        ["cfaas/executeflow", "cfaas/previewWorkflow"]
    );
}
