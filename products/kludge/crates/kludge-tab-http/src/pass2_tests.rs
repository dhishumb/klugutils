//! HTTP pass 2 (`docs/plans/http-pass-2.md`) end to end through the tab:
//! client certificates and the CA, Digest / NTLM / SigV4 on the wire,
//! cookies, history, the response diff, the runner's options and
//! report, the import / export formats and codegen. Sends go to local
//! servers (`test_support::serve` / `serve_tls`) - no network.

use std::sync::{Arc, Mutex};

use kludge_storage::{EnvStore, KvStore, Section};
use kludge_tab_api::{SessionCtx, Tab};

use crate::import::{blank_request, save_row};
use crate::test_support::{MemClip, MemKv, Req, keys, net_rt, respond, screen, serve, settle};
use crate::{Auth, AuthKind, Collection, HttpTab, Pane, REQUEST_TABS, ResponseState, SavedRequest};

pub(crate) struct Setup {
    pub t: HttpTab,
    pub clip: MemClip,
    pub store: EnvStore,
    pub kv: Arc<dyn KvStore>,
}

/// A tab on profile `dev` (http `base` = the server, plus `extra`) over a
/// collection `api` that `build` fills.
pub(crate) fn setup(
    rt: &tokio::runtime::Runtime,
    base: &str,
    extra: &[(&str, &str)],
    build: impl FnOnce(&mut Collection),
) -> Setup {
    let kv: Arc<dyn KvStore> = Arc::new(MemKv::default());
    let store = EnvStore::new(kv.clone());
    store.seed_defaults().unwrap();
    let mut dev = store.load("dev").unwrap().unwrap();
    dev.set(Section::Http, "base", base);
    for (k, v) in extra {
        dev.set(Section::Http, k, v);
    }
    store.save(&dev).unwrap();
    let mut c = Collection {
        name: "api".into(),
        ..Collection::default()
    };
    build(&mut c);
    c.normalize();
    save_row(&*kv, &c).unwrap();
    let mut t = HttpTab::new(kv.clone(), rt.handle().clone(), &SessionCtx::default());
    t.apply_tree_start(kludge_config::TreeStart::Open);
    let clip = MemClip::default();
    t.set_clip(Box::new(clip.clone()));
    t.profile_changed("dev");
    assert!(settle(&mut t, |t| !t.env_loading()));
    Setup { t, clip, store, kv }
}

pub(crate) fn get(name: &str, url: &str) -> SavedRequest {
    let mut r = blank_request(name, "GET");
    r.url = url.into();
    r
}

pub(crate) fn open(t: &mut HttpTab, name: &str) {
    let i = t.collections[0]
        .requests
        .iter()
        .position(|r| r.name == name)
        .unwrap();
    t.open_request_tab(0, i);
}

pub(crate) fn done(t: &HttpTab) -> Option<&crate::DoneResponse> {
    match &t.response {
        ResponseState::Done(d) => Some(d),
        _ => None,
    }
}

pub(crate) fn failed(t: &HttpTab) -> Option<&str> {
    match &t.response {
        ResponseState::Error(e) => Some(e.as_str()),
        _ => None,
    }
}

pub(crate) fn status(t: &HttpTab) -> String {
    t.status.as_ref().map(|s| s.0.clone()).unwrap_or_default()
}

/// Send the open request and wait for its answer (or its error).
pub(crate) fn send(t: &mut HttpTab) {
    t.response = ResponseState::None;
    keys(t, "s");
    assert!(
        settle(t, |t| done(t).is_some() || failed(t).is_some()),
        "{}",
        status(t)
    );
}

fn tls_file(name: &str) -> String {
    crate::test_support::fixture("tls")
        .join(name)
        .to_string_lossy()
        .into_owned()
}

/// Plan test 2: the client certificate and the CA reach the client
/// builder. A server that requires a client certificate signed by the
/// test CA accepts the profile's `_client_cert` / `_client_key` with
/// `_ca_cert`; without the certificate, or without the CA, it fails. The
/// Settings sub-tab says what is in force.
#[test]
fn client_cert_and_ca_reach_the_client() {
    let rt = net_rt();
    let base = crate::test_support::serve_tls(true);
    let ca = tls_file("ca.pem");
    let cert = tls_file("client.pem");
    let key = tls_file("client.key");
    let mut s = setup(
        &rt,
        &base,
        &[
            ("_ca_cert", &ca),
            ("_client_cert", &cert),
            ("_client_key", &key),
        ],
        |c| c.requests.push(get("mtls", "{{base}}/hello")),
    );
    let t = &mut s.t;
    open(t, "mtls");
    send(t);
    assert_eq!(
        done(t).map(|d| (d.status, d.body.as_str())),
        Some((200, "mtls ok")),
        "{:?}",
        failed(t)
    );

    t.focused = Pane::Request;
    t.request_tab = REQUEST_TABS.iter().position(|x| *x == "Settings").unwrap();
    let sc = screen(t, 200, 40);
    assert!(
        sc.contains("client cert ") && sc.contains("client.pem"),
        "{sc}"
    );
    assert!(sc.contains("CA ") && sc.contains("ca.pem"), "{sc}");

    // No client certificate: the server refuses the handshake.
    let mut p = s.store.load("dev").unwrap().unwrap();
    p.remove(Section::Http, "_client_cert");
    p.remove(Section::Http, "_client_key");
    s.store.save(&p).unwrap();
    let t = &mut s.t;
    t.profile_changed("dev");
    assert!(settle(t, |t| !t.env_loading()
        && t.live_conn().client_cert.is_none()));
    send(t);
    assert!(failed(t).is_some(), "sent without a client certificate");

    // No CA: the server's certificate is not trusted.
    let base2 = crate::test_support::serve_tls(false);
    let mut p = s.store.load("dev").unwrap().unwrap();
    p.remove(Section::Http, "_ca_cert");
    p.set(Section::Http, "base", &base2);
    s.store.save(&p).unwrap();
    let t = &mut s.t;
    t.profile_changed("dev");
    assert!(settle(t, |t| !t.env_loading() && t.live_conn().ca_cert.is_none()));
    send(t);
    assert!(failed(t).is_some(), "the test CA is not a built-in root");
    // With the CA it is.
    let mut p = s.store.load("dev").unwrap().unwrap();
    p.set(Section::Http, "_ca_cert", &ca);
    s.store.save(&p).unwrap();
    let t = &mut s.t;
    t.profile_changed("dev");
    assert!(settle(t, |t| !t.env_loading() && t.live_conn().ca_cert.is_some()));
    send(t);
    assert_eq!(done(t).map(|d| d.status), Some(200), "{:?}", failed(t));
}

/// A PKCS#12 file is refused with how to convert it.
#[test]
fn a_pkcs12_certificate_says_how_to_convert() {
    let c = crate::conn::Conn::resolve(1000, true, 10, |k| match k {
        "_client_cert" => Some("/tmp/me.p12".into()),
        _ => None,
    });
    let e = c.client().err().unwrap();
    assert!(e.contains("openssl pkcs12") && e.contains("PEM"), "{e}");
}

fn raw(s: &mut std::net::TcpStream, head: &str, body: &str) {
    use std::io::Write;
    let _ = write!(
        s,
        "HTTP/1.1 {head}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
}

/// A Digest server offering `algorithm`: a request without credentials
/// gets the challenge, a right answer 200, a wrong one 403.
fn digest_server(algorithm: &'static str, seen: Arc<Mutex<Vec<String>>>) -> String {
    serve(move |r: Req, s| {
        let Some(a) = r.header("authorization").map(str::to_string) else {
            let head = format!(
                "401 X\r\nwww-authenticate: Digest realm=\"kludge\", qop=\"auth\", algorithm={algorithm}, nonce=\"n0nce\", opaque=\"op\""
            );
            seen.lock().unwrap().push("challenge".into());
            return raw(s, &head, "");
        };
        seen.lock().unwrap().push(a.clone());
        let field = |k: &str| {
            a.split(", ")
                .find_map(|p| p.strip_prefix(&format!("{k}=")))
                .map(|v| v.trim_matches(['"', ' ']).to_string())
                .unwrap_or_default()
        };
        let c = crate::auth::digest::Challenge {
            realm: "kludge".into(),
            nonce: "n0nce".into(),
            opaque: Some("op".into()),
            algorithm: algorithm.into(),
            qop: vec!["auth".into()],
        };
        let (want, _) = crate::auth::digest::authorization(
            &c,
            "ada",
            "s3cret",
            &r.method,
            &r.path,
            &field("cnonce"),
        );
        if field("response") == want && field("uri") == r.path {
            respond(s, 200, "text/plain", "digest ok");
        } else {
            raw(s, "403 X", "bad digest");
        }
    })
}

/// Plan test 2: Digest against a fake server's challenge, both
/// algorithms: one retry with the answer, 200.
#[test]
fn digest_answers_the_challenge_with_md5_and_sha256() {
    for algorithm in ["MD5", "SHA-256"] {
        let rt = net_rt();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let base = digest_server(algorithm, seen.clone());
        let mut s = setup(&rt, &base, &[("pw", "s3cret")], |c| {
            let mut r = get("dig", "{{base}}/secret?x=1");
            r.auth = Auth {
                kind: AuthKind::Digest,
                basic_username: "ada".into(),
                basic_password: "{{pw}}".into(),
                ..Auth::default()
            };
            c.requests.push(r);
        });
        let t = &mut s.t;
        open(t, "dig");
        send(t);
        assert_eq!(
            done(t).map(|d| (d.status, d.body.as_str())),
            Some((200, "digest ok")),
            "{algorithm}: {:?}",
            seen.lock().unwrap()
        );
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 2, "one challenge, one answer");
        assert!(
            seen[1].starts_with("Digest username=\"ada\""),
            "{}",
            seen[1]
        );
        assert!(seen[1].contains(&format!("algorithm={algorithm}")));
        assert!(seen[1].contains("uri=\"/secret?x=1\""), "{}", seen[1]);
    }
}

/// Plan test 2: NTLM's three messages against a fake server that checks
/// the type 3's NTLMv2 proof with the password it knows.
#[test]
fn ntlm_handshake_on_the_wire() {
    use base64::{Engine, engine::general_purpose::STANDARD as B64};
    let rt = net_rt();
    let seen = Arc::new(Mutex::new(Vec::<String>::new()));
    let seen2 = seen.clone();
    let challenge = [7u8, 6, 5, 4, 3, 2, 1, 0];
    let base = serve(move |r: Req, s| {
        let a = r.header("authorization").unwrap_or("").to_string();
        seen2.lock().unwrap().push(a.clone());
        let Some(tok) = a.strip_prefix("NTLM ") else {
            return raw(s, "401 X\r\nwww-authenticate: NTLM", "");
        };
        let msg = B64.decode(tok).unwrap();
        match msg[8] {
            1 => {
                // A type 2: the challenge, target info `DM`.
                let info = [2u8, 0, 4, 0, b'D', 0, b'M', 0, 0, 0, 0, 0];
                let mut t2 = b"NTLMSSP\0".to_vec();
                t2.extend_from_slice(&2u32.to_le_bytes());
                t2.extend_from_slice(&[0, 0, 0, 0, 48, 0, 0, 0]);
                t2.extend_from_slice(&0xa288_8205u32.to_le_bytes());
                t2.extend_from_slice(&challenge);
                t2.extend_from_slice(&[0u8; 8]);
                t2.extend_from_slice(&(info.len() as u16).to_le_bytes());
                t2.extend_from_slice(&(info.len() as u16).to_le_bytes());
                t2.extend_from_slice(&48u32.to_le_bytes());
                t2.extend_from_slice(&info);
                let head = format!("401 X\r\nwww-authenticate: NTLM {}", B64.encode(t2));
                raw(s, &head, "");
            }
            3 => {
                let buf = |at: usize| {
                    let len = u16::from_le_bytes([msg[at], msg[at + 1]]) as usize;
                    let off = u32::from_le_bytes(msg[at + 4..at + 8].try_into().unwrap()) as usize;
                    msg[off..off + len].to_vec()
                };
                let nt = buf(20);
                let key = crate::auth::ntlm::ntowf_v2("ada", "pw", "CORP");
                let mut m = challenge.to_vec();
                m.extend_from_slice(&nt[16..]);
                if crate::auth::ntlm::hmac_md5(&key, &m)[..] == nt[..16] {
                    respond(s, 200, "text/plain", "ntlm ok");
                } else {
                    raw(s, "401 X", "bad proof");
                }
            }
            _ => raw(s, "400 X", ""),
        }
    });
    let mut s = setup(&rt, &base, &[], |c| {
        let mut r = get("win", "{{base}}/iis");
        r.auth = Auth {
            kind: AuthKind::Ntlm,
            basic_username: "ada".into(),
            basic_password: "pw".into(),
            ntlm_domain: "CORP".into(),
            ..Auth::default()
        };
        c.requests.push(r);
    });
    let t = &mut s.t;
    open(t, "win");
    send(t);
    assert_eq!(
        done(t).map(|d| (d.status, d.body.as_str())),
        Some((200, "ntlm ok")),
        "{:?}",
        seen.lock().unwrap()
    );
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 2, "type 1, then type 3");
    let t1 = B64.decode(seen[0].strip_prefix("NTLM ").unwrap()).unwrap();
    assert_eq!(t1, crate::auth::ntlm::negotiate());
}

/// Plan test 2: a SigV4-signed send carries the headers a server checks,
/// and its signature is the one the shared signer computes for that
/// request at that time.
#[test]
fn a_sigv4_send_has_the_right_headers() {
    let rt = net_rt();
    let got = Arc::new(Mutex::new(None::<Req>));
    let got2 = got.clone();
    let base = serve(move |r: Req, s| {
        *got2.lock().unwrap() = Some(r);
        respond(s, 200, "application/json", "{}");
    });
    let mut s = setup(&rt, &base, &[("AK", "AKIDEXAMPLE")], |c| {
        let mut r = blank_request("put", "POST");
        r.url = "{{base}}/prod/items".into();
        r.params = vec![
            crate::import::kv("b", "2", true),
            crate::import::kv("a", "1", true),
        ];
        r.body_kind = crate::BodyKind::Json;
        r.body = r#"{"n":1}"#.into();
        r.auth = Auth {
            kind: AuthKind::AwsV4,
            aws_access_key_id: "{{AK}}".into(),
            aws_secret_access_key: "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY".into(),
            aws_session_token: "SESSION".into(),
            aws_region: "eu-west-1".into(),
            aws_service: "execute-api".into(),
            ..Auth::default()
        };
        c.requests.push(r);
    });
    let t = &mut s.t;
    open(t, "put");
    send(t);
    assert_eq!(done(t).map(|d| d.status), Some(200), "{:?}", failed(t));
    let r = got.lock().unwrap().clone().unwrap();
    let date = r.header("x-amz-date").unwrap().to_string();
    assert_eq!(r.header("x-amz-security-token"), Some("SESSION"));
    let auth = r.header("authorization").unwrap();
    let scope = format!(
        "AKIDEXAMPLE/{}/eu-west-1/execute-api/aws4_request",
        &date[..8]
    );
    assert!(
        auth.starts_with(&format!("AWS4-HMAC-SHA256 Credential={scope}, SignedHeaders=content-type;host;x-amz-date;x-amz-security-token, Signature=")),
        "{auth}"
    );
    // The same request signed at the same time gives the same signature.
    let client = reqwest::Client::new();
    let mut again = client
        .post(format!("{base}/prod/items?b=2&a=1"))
        .header("content-type", "application/json")
        .body(r#"{"n":1}"#)
        .build()
        .unwrap();
    let keys = crate::auth::AwsKeys {
        access_key_id: "AKIDEXAMPLE".into(),
        secret_access_key: "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY".into(),
        session_token: "SESSION".into(),
        region: "eu-west-1".into(),
        service: "execute-api".into(),
    };
    crate::auth::sign_aws(
        &mut again,
        &keys,
        &kludge_sigv4::AmzTime::parse(&date).unwrap(),
    )
    .unwrap();
    assert_eq!(again.headers()["authorization"].to_str().unwrap(), auth);

    // A missing field fails the send naming it, nothing sent.
    *got.lock().unwrap() = None;
    t.auth.aws_region.clear();
    send(t);
    assert!(
        failed(t).is_some_and(|e| e.contains("region")),
        "{:?}",
        failed(t)
    );
    assert!(got.lock().unwrap().is_none());
}

/// The new kinds cycle with `t`, draw their fields (secrets masked) and
/// round-trip through Bruno's `auth:digest` / `auth:ntlm` / `auth:awsv4`.
#[test]
fn the_new_auth_kinds_draw_and_round_trip_through_bruno() {
    let rt = net_rt();
    let mut s = setup(&rt, "http://127.0.0.1:9", &[], |c| {
        c.requests.push(get("r", "{{base}}/x"));
    });
    let t = &mut s.t;
    open(t, "r");
    t.focused = Pane::Request;
    t.request_tab = REQUEST_TABS.iter().position(|x| *x == "Auth").unwrap();
    t.auth.kind = AuthKind::OAuth2;
    keys(t, "t");
    assert_eq!(t.auth.kind, AuthKind::Digest);
    keys(t, "t");
    assert_eq!(t.auth.kind, AuthKind::Ntlm);
    keys(t, "jj\n");
    for c in "CORP".chars() {
        keys(t, &c.to_string());
    }
    keys(t, "\n");
    assert_eq!(t.auth.ntlm_domain, "CORP");
    keys(t, "t");
    assert_eq!(t.auth.kind, AuthKind::AwsV4);
    t.auth.aws_secret_access_key = "topsecret".into();
    t.auth.aws_region = "us-east-1".into();
    let sc = screen(t, 160, 40);
    assert!(
        sc.contains("AWS SigV4") && sc.contains("Secret key"),
        "{sc}"
    );
    assert!(!sc.contains("topsecret"), "{sc}");
    keys(t, "t");
    assert_eq!(t.auth.kind, AuthKind::None);

    for a in [
        Auth {
            kind: AuthKind::Digest,
            basic_username: "u".into(),
            basic_password: "p".into(),
            ..Auth::default()
        },
        Auth {
            kind: AuthKind::Ntlm,
            basic_username: "u".into(),
            basic_password: "p".into(),
            ntlm_domain: "D".into(),
            ..Auth::default()
        },
        Auth {
            kind: AuthKind::AwsV4,
            aws_access_key_id: "AK".into(),
            aws_secret_access_key: "SK".into(),
            aws_session_token: "ST".into(),
            aws_region: "us-east-1".into(),
            aws_service: "s3".into(),
            ..Auth::default()
        },
    ] {
        let mut r = get("r", "https://x.invalid/");
        r.auth = a.clone();
        let text = crate::import::bruno::to_bru(&r, 1);
        let back = crate::import::bruno::parse_bru(&text, "r").request;
        assert_eq!(back.auth, a, "{text}");
        assert!(back.notes.is_empty(), "{}", back.notes);
    }
}

/// Type `text` into whatever has the keys, a char at a time.
fn typed(t: &mut HttpTab, text: &str) {
    for c in text.chars() {
        keys(t, &c.to_string());
    }
}

/// Clear the focused form field (its text is at most `n` chars).
fn clear_field(t: &mut HttpTab, n: usize) {
    keys(t, &"\x08".repeat(n));
}

/// A server that echoes the request's path and `Cookie` header.
fn echo_cookie() -> String {
    serve(|r: Req, s| {
        let body = serde_json::json!({ "path": r.path, "cookie": r.header("cookie") });
        respond(s, 200, "application/json", &body.to_string());
    })
}

/// Plan test 1: cookie CRUD through the Cookies view, and the jar as
/// edited goes out on the next send. Values masked until `v`.
#[test]
fn cookie_crud_through_the_view_and_the_jar_on_the_next_send() {
    let rt = net_rt();
    let base = echo_cookie();
    let mut s = setup(&rt, &base, &[], |c| {
        c.requests.push(get("who", "{{base}}/who"))
    });
    let t = &mut s.t;
    // `C` in the Collections tree.
    t.focused = Pane::Sidebar;
    keys(t, "C");
    assert_eq!(t.side_view, crate::profiles::SideView::Cookies);
    assert!(screen(t, 140, 40).contains("the jar is empty"));
    // `n`: a new cookie through the form.
    keys(t, "n");
    typed(t, "sid");
    keys(t, "\t");
    typed(t, "abc123");
    keys(t, "\t");
    typed(t, "127.0.0.1");
    keys(t, "\n");
    assert!(t.popup.is_none(), "{}", status(t));
    assert_eq!(t.jar().len(), 1);
    assert_eq!(t.jar()[0].path, "/");
    let sc = screen(t, 140, 40);
    assert!(sc.contains("sid") && sc.contains("********"), "{sc}");
    assert!(!sc.contains("abc123"), "masked until v: {sc}");
    keys(t, "v");
    assert!(screen(t, 140, 40).contains("abc123"));
    keys(t, "v");
    // Stored in the profile row.
    let stored = s.store.load("dev").unwrap().unwrap();
    assert_eq!(stored.cookies.len(), 1);
    // The next send carries it.
    let t = &mut s.t;
    open(t, "who");
    send(t);
    let body: serde_json::Value = serde_json::from_str(&done(t).unwrap().body).unwrap();
    assert_eq!(body["cookie"], "sid=abc123");

    // `e`: edit the value.
    t.focused = Pane::Sidebar;
    keys(t, "C");
    keys(t, "e");
    let form_value = match &t.popup {
        Some(crate::popup::Popup::Form { form, .. }) => form.value(1).to_string(),
        _ => panic!("no form"),
    };
    assert_eq!(form_value, "abc123");
    keys(t, "\t");
    clear_field(t, 12);
    typed(t, "xyz");
    keys(t, "\n");
    assert_eq!(t.jar()[0].value, "xyz");
    open(t, "who");
    send(t);
    let body: serde_json::Value = serde_json::from_str(&done(t).unwrap().body).unwrap();
    assert_eq!(body["cookie"], "sid=xyz");

    // Another domain; `D` clears only that domain's.
    t.focused = Pane::Sidebar;
    keys(t, "C");
    keys(t, "n");
    typed(t, "pref");
    keys(t, "\t\t");
    typed(t, "other.example");
    keys(t, "\t\t");
    typed(t, "2030-01-01 00:00");
    keys(t, "\t");
    clear_field(t, 1);
    typed(t, "y");
    keys(t, "\n");
    assert_eq!(t.jar().len(), 2);
    let pref = t.jar().iter().find(|c| c.name == "pref").unwrap();
    assert!(pref.secure && pref.expires_at.is_some());
    let i = t
        .cookie_order()
        .iter()
        .position(|&i| t.jar()[i].name == "pref")
        .unwrap();
    t.cookie_view.cursor = i;
    let sc = screen(t, 140, 40);
    assert!(
        sc.contains("2030-01-01 00:00") && sc.contains("secure"),
        "{sc}"
    );
    keys(t, "D");
    assert_eq!(t.jar().len(), 1);
    assert_eq!(t.jar()[0].name, "sid");
    // A bad expiry keeps the form open with the reason.
    keys(t, "n");
    typed(t, "x");
    keys(t, "\t\t");
    typed(t, "a.example");
    keys(t, "\t\t");
    typed(t, "someday");
    keys(t, "\n");
    assert!(t.popup.is_some());
    assert!(status(t).contains("expires"), "{}", status(t));
    keys(t, "\x1b");
    // `d` deletes, `X` (y) clears.
    keys(t, "n");
    typed(t, "tmp");
    keys(t, "\t\t");
    typed(t, "127.0.0.1");
    keys(t, "\n");
    assert_eq!(t.jar().len(), 2);
    keys(t, "d");
    assert_eq!(t.jar().len(), 1);
    keys(t, "X");
    assert!(matches!(t.prompt, Some(crate::Prompt::ClearJar)));
    assert!(screen(t, 140, 40).contains("delete all 1 cookie(s) of http:dev"));
    keys(t, "y");
    assert!(t.jar().is_empty());
    assert!(s.store.load("dev").unwrap().unwrap().cookies.is_empty());
    let t = &mut s.t;
    open(t, "who");
    send(t);
    let body: serde_json::Value = serde_json::from_str(&done(t).unwrap().body).unwrap();
    assert_eq!(body["cookie"], serde_json::Value::Null);
    // H / L walk the three views; Esc goes back to Collections.
    t.focused = Pane::Sidebar;
    t.side_view = crate::profiles::SideView::Collections;
    keys(t, "L");
    assert_eq!(t.side_view, crate::profiles::SideView::Profiles);
    keys(t, "L");
    assert_eq!(t.side_view, crate::profiles::SideView::Cookies);
    keys(t, "L");
    assert_eq!(t.side_view, crate::profiles::SideView::Collections);
    keys(t, "H");
    assert_eq!(t.side_view, crate::profiles::SideView::Cookies);
    keys(t, "\x1b");
    assert_eq!(t.side_view, crate::profiles::SideView::Collections);
}

/// A server answering `/a` with `A` (GET) and `/b` with `B` (POST, 201),
/// `/n` with a counter.
fn ab_server() -> String {
    let n = Arc::new(Mutex::new(0u32));
    serve(move |r: Req, s| match r.path.as_str() {
        "/a" => respond(s, 200, "text/plain", "A"),
        "/b" => respond(s, 201, "text/plain", "B"),
        "/big" => respond(s, 200, "text/plain", &"x".repeat(3000)),
        _ => {
            let mut g = n.lock().unwrap();
            *g += 1;
            respond(
                s,
                200,
                "application/json",
                &format!("{{\"n\": {}, \"same\": true}}", *g),
            );
        }
    })
}

/// Plan test 3: history search / filter and the stored response's reload.
/// A send from the tab records the URL as it went on the wire (the Params
/// rows in its query, `{{VARS}}` resolved); the history overlay's list,
/// its search and the "loaded" line show it with the secret query value
/// masked (the `show` rule, `kludge_storage::mask_query`).
#[test]
fn history_records_the_url_as_sent_and_the_overlay_masks_it() {
    let rt = net_rt();
    let seen = Arc::new(Mutex::new(Vec::<String>::new()));
    let s2 = seen.clone();
    let base = serve(move |r: Req, s| {
        s2.lock().unwrap().push(r.path.clone());
        respond(s, 200, "text/plain", "ok")
    });
    let mut s = setup(&rt, &base, &[("API_KEY", "k-tui-secret-3")], |c| {
        let mut r = get("login", "{{base}}/login");
        r.params = vec![
            crate::import::kv("api_key", "{{API_KEY}}", true),
            crate::import::kv("page", "2", true),
            crate::import::kv("off", "x", false),
        ];
        c.requests.push(r);
    });
    let t = &mut s.t;
    open(t, "login");
    send(t);
    assert_eq!(
        seen.lock().unwrap().last().map(String::as_str),
        Some("/login?api_key=k-tui-secret-3&page=2")
    );
    let rows = crate::history::load(&*s.kv);
    assert_eq!(rows.len(), 1);
    assert_eq!(
        rows[0].url,
        format!("{base}/login?api_key=k-tui-secret-3&page=2")
    );
    // The saved request keeps its Params table, not a query in the URL.
    assert_eq!(rows[0].request.as_ref().unwrap().url, "{{base}}/login");

    let t = &mut s.t;
    t.focused = Pane::Request;
    keys(t, "'");
    let shown = screen(t, 160, 40);
    assert!(shown.contains("/login?api_key=********&page=2"), "{shown}");
    assert!(!shown.contains("k-tui-secret-3"), "{shown}");
    // The search sees what the list shows: the page, never the secret.
    keys(t, "/");
    typed(t, "tui-secret");
    assert_eq!(t.hist.shown.len(), 0);
    keys(t, "\x1b");
    keys(t, "/");
    typed(t, "page=2");
    assert_eq!(t.hist.shown.len(), 1);
    keys(t, "\n");
    keys(t, "\n");
    assert!(!t.history_open);
    let st = status(t);
    assert!(st.contains("/login?api_key=********&page=2"), "{st}");
    assert!(!st.contains("k-tui-secret-3"), "{st}");
    // Loading it back gives the request its Params rows, as saved.
    assert_eq!(t.url, "{{base}}/login");
    assert_eq!(t.params.len(), 3);
}

#[test]
fn history_search_filter_and_reload() {
    let rt = net_rt();
    let base = ab_server();
    let mut s = setup(&rt, &base, &[], |c| {
        c.requests.push(get("a", "{{base}}/a"));
        let mut b = blank_request("b", "POST");
        b.url = "{{base}}/b".into();
        b.headers = vec![crate::import::kv("X-B", "1", true)];
        c.requests.push(b);
        c.requests.push(get("big", "{{base}}/big"));
    });
    let t = &mut s.t;
    open(t, "a");
    send(t);
    open(t, "b");
    send(t);
    t.focused = Pane::Request;
    keys(t, "'");
    assert!(t.history_open);
    assert_eq!(t.hist.shown.len(), 2);
    // `/` filters live; Enter keeps it.
    keys(t, "/");
    typed(t, "post");
    assert_eq!(t.hist.shown.len(), 1);
    assert!(screen(t, 140, 40).contains("(1 of 2)"));
    keys(t, "\n");
    assert_eq!(t.hist.filter, "post");
    assert_eq!(t.hist.shown.len(), 1);
    // Esc clears the search, then closes.
    keys(t, "\x1b");
    assert_eq!(t.hist.shown.len(), 2);
    keys(t, "/");
    typed(t, "201 b");
    assert_eq!(t.hist.shown.len(), 1);
    keys(t, "\x1b"); // drops the typed query
    assert_eq!(t.hist.shown.len(), 2);
    // `f`: the collection filter (all are api's), then all again.
    keys(t, "f");
    assert_eq!(t.hist.coll.as_deref(), Some("api"));
    assert!(screen(t, 140, 40).contains("collection: api"));
    keys(t, "f");
    assert_eq!(t.hist.coll, None);
    keys(t, "q");
    assert!(!t.history_open);
    // Enter loads the newest: request b and its response.
    open(t, "a");
    keys(t, "'");
    keys(t, "\n");
    assert!(!t.history_open);
    assert_eq!(crate::METHODS[t.method_idx], "POST");
    assert!(t.url.ends_with("/b"));
    assert!(t.headers.iter().any(|h| h.key == "X-B"));
    let d = done(t).unwrap();
    assert_eq!((d.status, d.body.as_str()), (201, "B"));
    assert!(status(t).contains("with its response"), "{}", status(t));
    // A body past [http] history_body_kb is cut (and says so).
    t.history_body_kb = 1;
    open(t, "big");
    send(t);
    keys(t, "'\n");
    assert_eq!(done(t).unwrap().body.len(), 1024);
    assert!(status(t).contains("cut"), "{}", status(t));
    // d deletes an entry; X y clears.
    keys(t, "'");
    assert_eq!(t.hist.shown.len(), 3);
    keys(t, "d");
    assert_eq!(t.hist.shown.len(), 2);
    assert_eq!(crate::history::load(&*s.kv).len(), 2);
    let t = &mut s.t;
    keys(t, "X");
    assert!(screen(t, 140, 40).contains("clear all 2 entries? y / n"));
    keys(t, "y");
    assert!(t.history_cache.is_empty());
    assert!(crate::history::load(&*s.kv).is_empty());
    assert!(
        s.kv.iter(crate::history::TREE_HISTORY_BODY, 0, 10)
            .unwrap()
            .is_empty()
    );
}

/// Plan test 3: a diff of two responses (the history's) and of an
/// example against the response; `D` swaps the sides, `<` / `>` walk.
#[test]
fn diff_two_responses_and_an_example() {
    let rt = net_rt();
    let base = ab_server();
    let mut s = setup(&rt, &base, &[], |c| {
        c.requests.push(get("count", "{{base}}/n"))
    });
    let t = &mut s.t;
    open(t, "count");
    send(t);
    send(t);
    assert!(done(t).unwrap().body.contains("\"n\": 2"));
    t.focused = Pane::Response;
    keys(t, "D");
    let items = match &t.popup {
        Some(crate::popup::Popup::Pick { items, .. }) => items.clone(),
        _ => panic!("no picker"),
    };
    assert_eq!(items.len(), 1, "the shown response is left out: {items:?}");
    assert!(items[0].starts_with("history"), "{items:?}");
    keys(t, "\n");
    assert!(settle(t, |t| t
        .resp_view
        .diff
        .as_ref()
        .is_some_and(|d| d.doc.is_some())));
    let rows = |t: &HttpTab| t.resp_view.diff.as_ref().unwrap().doc.clone().unwrap();
    let d = rows(t);
    use crate::resp_tools::Tag;
    assert!(
        d.rows.contains(&(Tag::Del, "  \"n\": 1,".into())),
        "{:?}",
        d.rows
    );
    assert!(d.rows.contains(&(Tag::Add, "  \"n\": 2,".into())));
    assert!(d.rows[0].1.starts_with("--- history"));
    // `D` swaps the sides.
    keys(t, "D");
    assert!(settle(t, |t| t
        .resp_view
        .diff
        .as_ref()
        .is_some_and(|d| d.doc.is_some())));
    let d = rows(t);
    assert!(
        d.rows.contains(&(Tag::Del, "  \"n\": 2,".into())),
        "{:?}",
        d.rows
    );
    assert!(d.rows[0].1.starts_with("--- current"));
    assert!(t.resp_view.diff.as_ref().unwrap().swapped);
    assert!(screen(t, 140, 40).contains("diff: current vs history"));
    keys(t, "q");
    assert!(t.resp_view.diff.is_none());
    // An example of the first, then the picker has both.
    keys(t, "+\n");
    send(t);
    t.focused = Pane::Response;
    keys(t, "D");
    let items = match &t.popup {
        Some(crate::popup::Popup::Pick { items, .. }) => items.clone(),
        _ => panic!("no picker"),
    };
    assert_eq!(items.len(), 3, "{items:?}");
    assert!(items[2].starts_with("example"), "{items:?}");
    keys(t, "3");
    assert!(settle(t, |t| t
        .resp_view
        .diff
        .as_ref()
        .is_some_and(|d| d.doc.is_some())));
    let d = rows(t);
    assert!(d.rows[0].1.starts_with("--- example"), "{:?}", d.rows[0]);
    assert!(
        d.rows.contains(&(Tag::Add, "  \"n\": 3,".into())),
        "{:?}",
        d.rows
    );
    // `<` walks to the previous source.
    keys(t, "<");
    assert!(settle(t, |t| t
        .resp_view
        .diff
        .as_ref()
        .is_some_and(|d| d.doc.is_some() && d.source == 1)));
    keys(t, "q");
}

/// Plan test 4: folder / collection scripts edited in the tree's `e`,
/// exported to Bruno and read back, run in Bruno's order.
#[test]
fn folder_scripts_edit_export_reimport_and_order() {
    use crossterm::event::Event;
    let rt = net_rt();
    let mut s = setup(&rt, "https://x.invalid", &[], |c| {
        c.folders = vec!["users".into()];
        c.pre_script = "// collection pre".into();
        let mut r = get("list", "{{base}}/users");
        r.folder = "users".into();
        r.pre_script = "// request pre".into();
        r.post_script = "// request post".into();
        c.requests.push(r);
    });
    let t = &mut s.t;
    keys(t, "je");
    keys(t, "ggdGi");
    t.handle_event(&Event::Paste(
        "auth {\n  mode: none\n}\n\nscript:pre-request {\n  // folder pre\n}\n\nscript:post-response {\n  // folder post\n}\n\ntests {\n  // folder tests\n}\n".into(),
    ));
    keys(t, "\x1b:wq\n");
    assert!(t.body_edit.is_none(), "{}", status(t));
    let stored = crate::load_collections(&*s.kv);
    let f = &stored[0].folder_settings["users"];
    assert_eq!(f.pre_script.trim(), "// folder pre");
    assert_eq!(f.tests.trim(), "// folder tests");
    // Run order: collection pre, folder pre, request pre; request post,
    // folder post; tests.
    let job = t.job_for(Some(0), &stored[0].requests[0].clone());
    let pre: Vec<&str> = job.pre.iter().map(|s| s.code.trim()).collect();
    assert_eq!(
        pre,
        vec!["// collection pre", "// folder pre", "// request pre"]
    );
    let post: Vec<&str> = job.post.iter().map(|s| s.code.trim()).collect();
    assert_eq!(
        post,
        vec!["// request post", "// folder post", "// folder tests"]
    );
    // Bruno export -> import: the same scripts.
    let dir = crate::import::scratch_dir("scripts-export").join("out");
    crate::import::bruno::export_folder(&stored[0], &dir).unwrap();
    let back = crate::import::bruno::read_folder(&dir).unwrap().collection;
    assert_eq!(back.pre_script.trim(), "// collection pre");
    let bf = &back.folder_settings["users"];
    assert_eq!(
        (bf.pre_script.trim(), bf.post_script.trim(), bf.tests.trim()),
        ("// folder pre", "// folder post", "// folder tests")
    );
}

/// A server for the runner: `/item/<id>` 200 except id 2 -> 500; every
/// path recorded in order.
fn run_server(seen: Arc<Mutex<Vec<String>>>) -> String {
    serve(move |r: Req, s| {
        seen.lock().unwrap().push(r.path.clone());
        if r.path == "/item/2" {
            respond(s, 500, "application/json", r#"{"error":"boom"}"#);
        } else {
            respond(s, 200, "application/json", r#"{"ok":true}"#);
        }
    })
}

fn runner_setup(rt: &tokio::runtime::Runtime, base: &str, dir: &std::path::Path) -> Setup {
    let mut s = setup(rt, base, &[], |c| {
        c.folders = vec!["flow".into()];
        let mut a = get("item", "{{base}}/item/{{id}}");
        a.folder = "flow".into();
        a.asserts = "status == 200".into();
        let mut b = get("name", "{{base}}/name/{{name}}");
        b.folder = "flow".into();
        c.requests.push(a);
        c.requests.push(b);
    });
    // The report and the data file resolve in the session's directory.
    s.t.ctx = SessionCtx::new(dir.to_path_buf(), String::new());
    s
}

/// Plan test 4: the runner with 3 iterations over a CSV (each row's
/// columns as vars), a delay, bail, and the JUnit report's shape.
#[test]
fn runner_iterations_csv_delay_bail_and_junit() {
    let rt = net_rt();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let base = run_server(seen.clone());
    let dir = crate::import::scratch_dir("runner-csv");
    std::fs::write(
        dir.join("rows.csv"),
        "id,name\n1,ada\n3,\"grace, h\"\n4,linus\n",
    )
    .unwrap();
    let mut s = runner_setup(&rt, &base, &dir);
    let t = &mut s.t;
    // The folder row, Enter, `o`: the options form.
    keys(t, "j\n");
    assert!(matches!(t.prompt, Some(crate::Prompt::Run(_))));
    assert!(screen(t, 160, 40).contains("o options"));
    keys(t, "o");
    assert!(matches!(t.popup, Some(crate::popup::Popup::Form { .. })));
    keys(t, "\t");
    typed(t, "rows.csv");
    keys(t, "\t");
    clear_field(t, 1);
    typed(t, "20");
    keys(t, "\n");
    assert!(t.popup.is_none(), "{}", status(t));
    assert!(settle(t, |t| !t.runner.running()), "{}", status(t));
    let r = t.runner.runs.last().unwrap();
    assert_eq!((r.iterations, r.rows.len()), (3, 6));
    assert_eq!(
        *seen.lock().unwrap(),
        vec![
            "/item/1",
            "/name/ada",
            "/item/3",
            "/name/grace,%20h",
            "/item/4",
            "/name/linus"
        ]
    );
    assert!(
        r.rows
            .iter()
            .all(|x| x.state == crate::runner::RowState::Pass)
    );
    assert!(
        r.total_ms.unwrap() >= 5 * 20,
        "the delay sits between the six requests"
    );
    let sc = screen(t, 160, 40);
    assert!(
        sc.contains("2 request(s) x 3 iterations") && sc.contains("iter"),
        "{sc}"
    );

    // `s`: the JUnit report.
    keys(t, "s");
    assert!(matches!(t.popup, Some(crate::popup::Popup::Form { .. })));
    keys(t, "\n");
    assert!(
        settle(t, |t| t.resp_io.is_none() && status(t).contains("saved")),
        "{}",
        status(t)
    );
    let xml = std::fs::read_to_string(dir.join("run-api-flow.xml")).unwrap();
    assert!(xml.starts_with("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<testsuites name=\"api/flow\" tests=\"6\" failures=\"0\" errors=\"0\""), "{xml}");
    assert!(
        xml.contains(
            "<testsuite name=\"api/flow\" tests=\"6\" failures=\"0\" errors=\"0\" skipped=\"0\""
        ),
        "{xml}"
    );
    assert!(
        xml.contains("<testcase classname=\"api/flow\" name=\"[iteration 2] name\" time=\""),
        "{xml}"
    );
    assert_eq!(xml.matches("<testcase ").count(), 6);
    keys(t, "q");

    // Bail: id 2 fails, the run stops there.
    seen.lock().unwrap().clear();
    std::fs::write(
        dir.join("bail.json"),
        r#"[{"id": 1, "name": "a"}, {"id": 2, "name": "b"}, {"id": 5, "name": "c"}]"#,
    )
    .unwrap();
    t.focused = Pane::Sidebar;
    keys(t, "\no");
    keys(t, "\t");
    typed(t, "bail.json");
    keys(t, "\t\t");
    clear_field(t, 1);
    typed(t, "y");
    keys(t, "\n");
    assert!(settle(t, |t| !t.runner.running()), "{}", status(t));
    let r = t.runner.runs.last().unwrap();
    assert!(r.bailed);
    assert_eq!(*seen.lock().unwrap(), vec!["/item/1", "/name/a", "/item/2"]);
    let states: Vec<crate::runner::RowState> = r.rows.iter().map(|x| x.state).collect();
    use crate::runner::RowState::*;
    assert_eq!(states, vec![Pass, Pass, Fail, Skipped, Skipped, Skipped]);
    assert!(status(t).contains("(bailed)"), "{}", status(t));
    let xml = r.junit();
    assert!(xml.contains("tests=\"6\" failures=\"1\""), "{xml}");
    assert!(
        xml.contains("<failure message=\"status == 200 (got 500)\">"),
        "{xml}"
    );
    assert_eq!(
        xml.matches("<skipped message=\"bail: the run stopped at a failure\"/>")
            .count(),
        3
    );
    let json: serde_json::Value = serde_json::from_str(&r.json()).unwrap();
    assert_eq!(
        (
            json["passed"].as_u64(),
            json["failed"].as_u64(),
            json["bailed"].as_bool()
        ),
        (Some(2), Some(1), Some(true))
    );
    assert_eq!(json["steps"][2]["checks"][0]["pass"], false);
    // A bad data file keeps the form open with the reason.
    keys(t, "q");
    t.focused = Pane::Sidebar;
    keys(t, "\no\t");
    typed(t, "nope.csv");
    keys(t, "\n");
    assert!(t.popup.is_some());
    assert!(status(t).contains("nope.csv"), "{}", status(t));
}

/// Plan test 4: `kludge http run`'s engine - the exit code, the report.
#[test]
fn headless_run_exit_code_and_report() {
    let rt = net_rt();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let base = run_server(seen.clone());
    let dir = crate::import::scratch_dir("headless");
    std::fs::write(dir.join("ok.csv"), "id,name\n1,a\n3,b\n").unwrap();
    std::fs::write(dir.join("bad.csv"), "id,name\n1,a\n2,b\n").unwrap();
    let s = runner_setup(&rt, &base, &dir);
    let opts = |data: &str| crate::HeadlessRun {
        target: "API/Flow".into(),
        profile: "dev".into(),
        data: Some(data.into()),
        cwd: dir.clone(),
        ..crate::HeadlessRun::default()
    };
    let out = crate::run_headless(s.kv.clone(), rt.handle().clone(), &opts("ok.csv")).unwrap();
    assert_eq!((out.tally(), out.exit_code()), ((4, 0), 0));
    assert!(
        out.text().contains("run api/flow: 4 passed, 0 failed"),
        "{}",
        out.text()
    );
    let out = crate::run_headless(s.kv.clone(), rt.handle().clone(), &opts("bad.csv")).unwrap();
    assert_eq!((out.tally(), out.exit_code()), ((3, 1), 1));
    let xml = out.report_for(std::path::Path::new("r.xml"));
    assert!(xml.contains("failures=\"1\""), "{xml}");
    assert!(
        out.report_for(std::path::Path::new("r.json"))
            .trim_start()
            .starts_with('{')
    );
    assert!(
        out.text().contains("x status == 200  got 500"),
        "{}",
        out.text()
    );
    // Bad targets / profiles are errors, not runs.
    let mut o = opts("ok.csv");
    o.target = "api/nope".into();
    assert!(
        crate::run_headless(s.kv.clone(), rt.handle().clone(), &o)
            .err()
            .unwrap()
            .contains("no folder")
    );
    o.target = "zzz".into();
    assert!(
        crate::run_headless(s.kv.clone(), rt.handle().clone(), &o)
            .err()
            .unwrap()
            .contains("no collection")
    );
    o.target = "api".into();
    o.profile = "ghost".into();
    assert!(
        crate::run_headless(s.kv.clone(), rt.handle().clone(), &o)
            .err()
            .unwrap()
            .contains("no profile")
    );
    // Nothing written back: no history, no cookies.
    assert!(crate::history::load(&*s.kv).is_empty());
}

/// Plan test 6 through the tab: `yC`, the picker, the clipboard.
#[test]
fn yc_capital_copies_the_request_as_code() {
    let rt = net_rt();
    let mut s = setup(&rt, "https://api.example.com", &[("tok", "t0k")], |c| {
        let mut r = get("me", "{{base}}/me");
        r.auth = Auth {
            kind: AuthKind::Bearer,
            bearer_token: "{{tok}}".into(),
            ..Auth::default()
        };
        c.requests.push(r);
    });
    let t = &mut s.t;
    open(t, "me");
    t.focused = Pane::Request;
    keys(t, "yC");
    let sc = screen(t, 140, 40);
    for want in [
        "fetch (JavaScript)",
        "Python requests",
        "HTTPie",
        "Go net/http",
        "Rust reqwest",
    ] {
        assert!(sc.contains(want), "{want}: {sc}");
    }
    keys(t, "2");
    assert!(t.popup.is_none());
    let py = s.clip.0.lock().unwrap().clone();
    assert!(py.starts_with("import requests\n"), "{py}");
    assert!(py.contains("\"Authorization\": \"Bearer t0k\""), "{py}");
    assert!(py.contains("url = \"https://api.example.com/me\""), "{py}");
    assert!(status(&s.t).contains("Python requests"));
    // From the response pane's y chord too.
    let t = &mut s.t;
    t.show_response(200, vec![], "x");
    t.focused = Pane::Response;
    keys(t, "yC4");
    assert!(s.clip.0.lock().unwrap().starts_with("package main"));
}

/// `yC` -> hurl (the row after the languages): the live request - an
/// unsaved URL edit included - as hurl on the clipboard, `{{KEY}}` kept
/// and no profile value; a script is named in the status.
#[test]
fn yc_capital_hurl_copies_the_live_request() {
    let rt = net_rt();
    let mut s = setup(
        &rt,
        "https://api.example.com",
        &[("tok", "t0k-4711")],
        |c| {
            let mut r = get("me", "{{base}}/me");
            r.auth = Auth {
                kind: AuthKind::Bearer,
                bearer_token: "{{tok}}".into(),
                ..Auth::default()
            };
            r.pre_script = "bru.setVar('n', 1);".into();
            c.requests.push(r);
        },
    );
    let t = &mut s.t;
    open(t, "me");
    // An unsaved edit: the working copy, not the stored request.
    t.url = "{{base}}/me/unsaved".into();
    t.dirty = true;
    t.focused = Pane::Request;
    keys(t, "yC");
    let sc = screen(t, 140, 40);
    assert!(sc.contains("hurl ({{KEY}} kept"), "{sc}");
    keys(t, "6");
    assert!(t.popup.is_none());
    let text = s.clip.0.lock().unwrap().clone();
    assert_eq!(text, s.t.live_hurl().text);
    assert!(text.starts_with("# kludge http hurl api/me\n"), "{text}");
    assert!(text.contains("GET {{base}}/me/unsaved"), "{text}");
    assert!(text.contains("Authorization: Bearer"), "{text}");
    for value in ["t0k-4711", "api.example.com"] {
        assert!(!text.contains(value), "{value} in {text}");
    }
    assert_eq!(s.t.collections[0].requests[0].url, "{{base}}/me");
    let st = status(&s.t);
    assert!(st.starts_with("copied as hurl ("), "{st}");
    assert!(
        st.ends_with(
            ", 1 warning: api/me: 1 script(s) exported as comments (hurl runs no scripts)"
        ),
        "{st}"
    );
    // A request without a script copies with no warning.
    let t = &mut s.t;
    t.pre_script.clear();
    keys(t, "yC6");
    assert!(!status(t).contains("warning"), "{}", status(t));
}

/// The help reminder: every key this pass added is in `?` - the Here
/// section of its state and the tab's help sections.
#[test]
fn help_lists_every_new_key() {
    let rt = net_rt();
    let mut s = setup(&rt, "https://x.invalid", &[], |c| {
        c.requests.push(get("r", "{{base}}/r"))
    });
    let t = &mut s.t;
    open(t, "r");
    let section_has = |sec: &kludge_tab_api::HelpSection, keys: &[&str]| {
        for k in keys {
            assert!(
                sec.bindings
                    .iter()
                    .any(|(key, _)| key.split([',', '/']).any(|p| p.trim() == *k) || key == k),
                "{}: no `{k}` in {:?}",
                sec.title,
                sec.bindings
            );
        }
    };
    let all = t.help_sections();
    let find = |title: &str| {
        all.iter()
            .find(|s| s.title == title)
            .unwrap_or_else(|| panic!("{title}"))
    };
    section_has(find("HTTP - every area"), &["yC", "'"]);
    section_has(
        find("HTTP - Collections tree"),
        &["C", "X", "I", "H / L", "zR", "zM", "za", "a", "d"],
    );
    section_has(
        find("HTTP - run? (Enter on a collection or folder)"),
        &["o", "y"],
    );
    section_has(find("HTTP - runner"), &["s"]);
    section_has(
        find("HTTP - Cookies"),
        &["v", "n", "d", "D", "X", "e", "Enter", "Esc"],
    );
    section_has(find("HTTP - history (')"), &["/", "f", "d", "X", "Enter"]);
    section_has(find("HTTP - response diff"), &["D", "<", ">", "n", "q"]);
    assert!(
        find("HTTP - request Auth")
            .bindings
            .iter()
            .any(|(k, d)| k.contains("t / T") && d.contains("AWS SigV4"))
    );
    assert!(
        find("HTTP - request Settings")
            .bindings
            .iter()
            .any(|(_, d)| d.contains("_client_cert"))
    );

    // Here, per state.
    t.focused = Pane::Sidebar;
    let tree = t.help_here();
    assert_eq!(tree.title, "Here: Collections tree");
    section_has(&tree, &["C", "H / L"]);
    keys(t, "C");
    let here = t.help_here();
    assert_eq!(here.title, "Here: Cookies");
    section_has(&here, &["v", "d", "D", "X", "n", "Esc"]);
    keys(t, "\x1b");
    keys(t, "'");
    let here = t.help_here();
    assert_eq!(here.title, "Here: history");
    section_has(&here, &["/", "f", "X", "d"]);
    keys(t, "q");
    t.show_response(200, vec![], "x");
    t.focused = Pane::Response;
    let here = t.help_here();
    section_has(&here, &["yC"]);
    assert!(
        here.bindings
            .iter()
            .any(|(k, d)| k.contains('D') && d.contains("history"))
    );
    t.show_diff_sample("y");
    let here = t.help_here();
    assert_eq!(here.title, "Here: response diff");
    section_has(&here, &["D", "<", ">"]);
    keys(t, "q");
    t.show_run_sample("pf");
    section_has(&t.help_here(), &["s"]);
    keys(t, "q");
    // A popup's Here.
    t.focused = Pane::Request;
    keys(t, "yC");
    let here = t.help_here();
    assert_eq!(here.title, "Here: copy as code");
    assert!(here.bindings.iter().any(|(k, _)| k.contains("1-9")));
    keys(t, "\x1b");
    // The `y` chord's which-key sheet lists `C` (and `c`).
    t.focused = Pane::Request;
    keys(t, "y");
    let sheet = t.which_key().expect("the y sheet");
    assert_eq!(sheet.level, "http/y");
    for k in ["C", "c", "h", "p", "q", "y"] {
        assert!(
            sheet.entries.iter().any(|e| e.key == k),
            "{k}: {:?}",
            sheet.entries
        );
    }
    keys(t, "\x1b");
    assert!(t.which_key().is_none());
    // The run question says `o`.
    t.focused = Pane::Sidebar;
    t.side_view = crate::profiles::SideView::Collections;
    t.sidebar_cursor = 0;
    keys(t, "\n");
    assert!(t.hint_row().iter().any(|(k, _)| *k == "o"));
}
