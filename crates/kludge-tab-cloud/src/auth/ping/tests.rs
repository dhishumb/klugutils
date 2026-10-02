//! The Ping login: HTML parsing on PingFederate-shaped fixtures, and the
//! whole flow against a loopback fake Ping + STS (no network).

use super::*;
use std::io::{BufRead, BufReader, Read, Write};
use std::sync::Mutex;

const PW: &str = "pa&ss w=rd-SECRET";

/// Shaped like a PingFederate HTML Form Adapter page: the form posts to
/// a resume URL, the button is a script link, a script string and a
/// comment hold decoy forms.
const LOGIN_PAGE: &str = r#"<!DOCTYPE html>
<html lang="en" dir="ltr">
<head>
<meta charset="utf-8">
<title>Sign On</title>
<script type="text/javascript">
  function postOk() { document.forms[0]['pf.ok'].value = 'clicked'; document.forms[0].submit(); }
  var decoy = '<form action="/evil"><input type="password" name="x"></form>';
</script>
<style>.x > a { color: red }</style>
</head>
<body onload="setFocus()">
<!-- <form action="/commented"><input name="old"></form> -->
<div class="ping-container">
 <form method="POST" action="/idp/AbCdE/resumeSAML20/idp/startSSO.ping" autocomplete="off">
   <div class="ping-input-label">Username</div>
   <input id="username" type="text" size="36" name="pf.username" value="" autocorrect="off">
   <div class="ping-input-label">Password</div>
   <input id="password" type="password" size="36" name="pf.pass">
   <input type="checkbox" name="pf.rememberUsername" id="rememberUsername" >
   <input type="hidden" name="pf.ok" value="" id="ok"/>
   <input type="hidden" name="pf.cancel" value="" id="cancel"/>
   <input type="hidden" name="pf.adapterId" value="HTMLFormAdapter"/>
   <a href="javascript:void(0)" onclick="postOk();" class="ping-button">Sign On</a>
 </form>
</div>
</body></html>"#;

/// Ping's no-script resume page: hidden inputs, a `<noscript>` submit.
const PASS_PAGE: &str = r#"<html><head><title>Submit Form</title></head>
<body onload="javascript:document.forms[0].submit()">
<noscript><p><strong>Note:</strong> Since your browser does not support JavaScript,
you must press the Resume button once to proceed.</p></noscript>
<form method="post" action="../final?x=1&amp;y=2">
<input type="hidden" name="RelayState" value="rs-1"/>
<input type='hidden' name='REF' value='ref&#x2F;x&lt;'/>
<noscript><input type="submit" value="Resume"/></noscript>
</form></body></html>"#;

const OTP_PAGE: &str = r#"<html><head><title>Enter Passcode</title></head><body>
<form id="otp-form" method="post" action="/idp/otp">
<input type="text" name="otp" autocomplete="one-time-code">
<input type="hidden" name="pf.adapterId" value="PingIDAdapter">
</form><p>Enter the verification code from your device.</p></body></html>"#;

const ODD_PAGE: &str = r#"<html><head><title>Scheduled Maintenance</title></head><body>
<form action="/search"><input type="text" name="q"></form>
<p>We'll be back soon.</p></body></html>"#;

fn saml_page(b64: &str) -> String {
    format!(
        r#"<html><head><title>Submit Form</title></head>
<body onload="document.forms[0].submit()"><form method="post" action="https://signin.aws.amazon.com/saml">
<input type="hidden" name="SAMLResponse" value="{b64}"/><input type="hidden" name="RelayState" value=""/>
<noscript><input type="submit" value="Resume"/></noscript></form></body></html>"#
    )
}

// ---------------------------------------------------------------- parsing

#[test]
fn a_ping_login_page_parses() {
    let forms = parse_forms(LOGIN_PAGE);
    assert_eq!(forms.len(), 1, "the script and comment decoys are skipped");
    let f = &forms[0];
    assert_eq!(f.method, "post");
    assert_eq!(f.action, "/idp/AbCdE/resumeSAML20/idp/startSSO.ping");
    assert_eq!(
        f.field_names(),
        [
            "pf.username",
            "pf.pass",
            "pf.rememberUsername",
            "pf.ok",
            "pf.cancel",
            "pf.adapterId"
        ]
    );
    assert_eq!(f.password_input().unwrap().name, "pf.pass");
    assert!(!f.is_pass_through());
    assert_eq!(page_title(LOGIN_PAGE).as_deref(), Some("Sign On"));
    assert_eq!(
        f.login_fields("me", "pw"),
        [
            ("pf.username".to_string(), "me".to_string()),
            ("pf.pass".into(), "pw".into()),
            ("pf.ok".into(), "clicked".into()),
            ("pf.cancel".into(), "".into()),
            ("pf.adapterId".into(), "HTMLFormAdapter".into()),
        ],
        "the unchecked box is left out, pf.ok clicked"
    );
    // Other names: the password input's and the first text field's.
    let other = parse_forms(
        r#"<FORM ACTION=login METHOD=post><input name=user type=email>
           <INPUT TYPE=PASSWORD NAME=secret><input type=hidden name=t value="a b"></FORM>"#,
    );
    assert_eq!(
        other[0].login_fields("me", "pw"),
        [
            ("user".to_string(), "me".to_string()),
            ("secret".into(), "pw".into()),
            ("t".into(), "a b".into()),
        ]
    );
    // No names at all: Ping's.
    let bare = Form {
        inputs: vec![Input {
            name: String::new(),
            value: String::new(),
            kind: "password".into(),
            checked: false,
        }],
        ..Form::default()
    };
    assert_eq!(
        bare.login_fields("me", "pw"),
        [
            ("pf.username".to_string(), "me".to_string()),
            ("pf.pass".into(), "pw".into())
        ]
    );
    // Debug never shows a value.
    let saml = parse_forms(&saml_page("SECRETB64"));
    assert!(!format!("{saml:?}").contains("SECRETB64"));
}

#[test]
fn a_pass_through_page_parses() {
    let forms = parse_forms(PASS_PAGE);
    assert_eq!(forms.len(), 1);
    let f = &forms[0];
    assert!(f.is_pass_through() && f.password_input().is_none());
    assert_eq!(f.action, "../final?x=1&y=2");
    assert_eq!(
        f.fields(),
        [
            ("RelayState".to_string(), "rs-1".to_string()),
            ("REF".into(), "ref/x<".into())
        ],
        "entities decoded, the submit button left out"
    );
    assert!(visible_text(PASS_PAGE).starts_with("Note: Since your browser"));
    assert!(second_factor(PASS_PAGE, &forms).is_none());
    assert!(second_factor(LOGIN_PAGE, &parse_forms(LOGIN_PAGE)).is_none());
    // An unclosed form ends at the next one.
    let two = parse_forms("<form action=a><input name=x><form action=b><input name=y>");
    assert_eq!(two.len(), 2);
    assert_eq!((two[0].action.as_str(), two[1].action.as_str()), ("a", "b"));
    assert_eq!(two[1].method, "get");
}

#[test]
fn actions_resolve_against_the_page() {
    let base = "https://sso.example.com/idp/a/start.ping?PartnerSpId=x#frag";
    for (href, want) in [
        ("", "https://sso.example.com/idp/a/start.ping?PartnerSpId=x"),
        ("https://other.example/x?y=1", "https://other.example/x?y=1"),
        ("HTTP://Other.example/x", "HTTP://Other.example/x"),
        ("//cdn.example/p", "https://cdn.example/p"),
        ("/idp/resume?a=1", "https://sso.example.com/idp/resume?a=1"),
        ("?q=2", "https://sso.example.com/idp/a/start.ping?q=2"),
        ("next.ping", "https://sso.example.com/idp/a/next.ping"),
        ("./next.ping#x", "https://sso.example.com/idp/a/next.ping"),
        ("../b/c?z=1", "https://sso.example.com/idp/b/c?z=1"),
        ("../../../../top", "https://sso.example.com/top"),
        (
            "login?next=http://x",
            "https://sso.example.com/idp/a/login?next=http://x",
        ),
    ] {
        assert_eq!(resolve(base, href).unwrap(), want, "{href}");
    }
    assert_eq!(
        resolve("http://127.0.0.1:9/a", "b").unwrap(),
        "http://127.0.0.1:9/b"
    );
    assert_eq!(
        resolve("http://127.0.0.1:9", "/x").unwrap(),
        "http://127.0.0.1:9/x"
    );
    assert!(resolve(base, "javascript:void(0)").is_err());
    assert_eq!(
        host_of("https://u@SSO.example.com:8443/x"),
        "sso.example.com"
    );
    assert_eq!(where_of("https://h/p?SAMLRequest=abc"), "https://h/p");
}

#[test]
fn the_jar_keys_cookies_by_host() {
    let mut j = Jar::default();
    j.store("sso.example.com", "PF=abc; Path=/; Secure; HttpOnly");
    j.store("sso.example.com", "wide=1; Domain=.example.com");
    j.store("other.test", "x=y");
    assert_eq!(
        j.header("sso.example.com").as_deref(),
        Some("PF=abc; wide=1")
    );
    assert_eq!(j.header("a.example.com").as_deref(), Some("wide=1"));
    assert_eq!(j.header("example.org"), None);
    j.store("sso.example.com", "PF=new");
    j.store("sso.example.com", "wide=; Domain=example.com; Max-Age=0");
    assert_eq!(j.header("sso.example.com").as_deref(), Some("PF=new"));
    j.store(
        "sso.example.com",
        "PF=; expires=Thu, 01 Jan 1970 00:00:00 GMT",
    );
    assert_eq!(j.header("sso.example.com"), None);
}

#[test]
fn second_factor_and_unexpected_pages_are_named() {
    let m = second_factor(OTP_PAGE, &parse_forms(OTP_PAGE)).unwrap();
    assert_eq!(
        m,
        "Ping asks for a second factor (form fields: otp; page: Enter Passcode) - not \
         supported yet"
    );
    let push = r#"<html><body><form method=post action=/poll>
        <input type=hidden name=status value=wait></form>
        <p>Approve the sign-on on your phone</p></body></html>"#;
    assert_eq!(
        second_factor(push, &parse_forms(push)).unwrap(),
        "Ping asks for a second factor (page text mentions `approve`) - not supported yet"
    );
    assert!(second_factor(ODD_PAGE, &parse_forms(ODD_PAGE)).is_none());
    assert_eq!(
        unexpected(ODD_PAGE, &parse_forms(ODD_PAGE)),
        "unexpected Ping page: Scheduled Maintenance, form fields: q"
    );
    let bare = "<p>Something   went\n wrong \u{e9} sorry</p>";
    assert_eq!(
        unexpected(bare, &[]),
        "unexpected Ping page: Something went wrong ? sorry, form fields: none"
    );
}

// --------------------------------------------------------------- the fake

#[derive(Clone, Debug)]
struct Req {
    method: String,
    path: String,
    cookie: String,
    body: String,
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Ok,
    Otp,
    Odd,
    Loop,
    StsError,
}

struct Fake {
    base: String,
    log: Arc<Mutex<Vec<Req>>>,
}

fn url_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < b.len() => {
                out.push(u8::from_str_radix(&s[i + 1..i + 3], 16).unwrap());
                i += 2;
            }
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8(out).unwrap()
}

fn form_of(body: &str) -> Vec<(String, String)> {
    body.split('&')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            (url_decode(k), url_decode(v))
        })
        .collect()
}

fn get<'a>(f: &'a [(String, String)], k: &str) -> &'a str {
    f.iter()
        .find(|(n, _)| n == k)
        .map_or("", |(_, v)| v.as_str())
}

const ROLE_A: &str = "arn:aws:iam::111111111111:role/Admin";
const SAML_XML: &str = r#"<samlp:Response xmlns:samlp="urn:oasis:names:tc:SAML:2.0:protocol"><saml:Assertion xmlns:saml="urn:oasis:names:tc:SAML:2.0:assertion"><saml:AttributeStatement><saml:Attribute Name="https://aws.amazon.com/SAML/Attributes/Role"><saml:AttributeValue>arn:aws:iam::111111111111:role/Admin,arn:aws:iam::111111111111:saml-provider/Ping</saml:AttributeValue><saml:AttributeValue>arn:aws:iam::222222222222:saml-provider/Ping,arn:aws:iam::222222222222:role/ReadOnly</saml:AttributeValue></saml:Attribute><saml:Attribute Name="https://aws.amazon.com/SAML/Attributes/SessionDuration"><saml:AttributeValue>7200</saml:AttributeValue></saml:Attribute></saml:AttributeStatement></saml:Assertion></samlp:Response>"#;

fn b64(s: &str) -> String {
    base64::Engine::encode(&base64::engine::general_purpose::STANDARD, s)
}

fn respond(s: &mut std::net::TcpStream, status: u16, headers: &[(&str, &str)], body: &str) {
    let mut h = String::new();
    for (k, v) in headers {
        h.push_str(&format!("{k}: {v}\r\n"));
    }
    let _ = write!(
        s,
        "HTTP/1.1 {status} X\r\n{h}content-type: text/html\r\ncontent-length: {}\r\n\
         connection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = s.flush();
}

const STS_OK: &str = "<AssumeRoleWithSAMLResponse xmlns=\"https://sts.amazonaws.com/doc/2011-06-15/\"><AssumeRoleWithSAMLResult><Credentials><AccessKeyId>ASIAPING</AccessKeyId><SecretAccessKey>sts-secret</SecretAccessKey><SessionToken>tok-DUR</SessionToken><Expiration>2030-01-02T03:04:05Z</Expiration></Credentials></AssumeRoleWithSAMLResult></AssumeRoleWithSAMLResponse>";
const STS_DENIED: &str = "<ErrorResponse xmlns=\"https://sts.amazonaws.com/doc/2011-06-15/\"><Error><Type>Sender</Type><Code>AccessDenied</Code><Message>Not authorized to perform sts:AssumeRoleWithSAML</Message></Error><RequestId>r</RequestId></ErrorResponse>";

/// One request off `s`: method, path, cookie header, body.
fn read_req(s: &std::net::TcpStream) -> Option<Req> {
    let mut r = BufReader::new(s.try_clone().unwrap());
    let mut line = String::new();
    if r.read_line(&mut line).unwrap_or(0) == 0 {
        return None;
    }
    let mut parts = line.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let path = parts.next().unwrap_or("").to_string();
    let (mut len, mut cookie) = (0usize, String::new());
    loop {
        let mut h = String::new();
        if r.read_line(&mut h).unwrap_or(0) == 0 || h.trim().is_empty() {
            break;
        }
        if let Some((k, v)) = h.split_once(':') {
            match k.trim().to_ascii_lowercase().as_str() {
                "content-length" => len = v.trim().parse().unwrap_or(0),
                "cookie" => cookie = v.trim().to_string(),
                _ => {}
            }
        }
    }
    let mut body = vec![0u8; len];
    let _ = r.read_exact(&mut body);
    Some(Req {
        method,
        path,
        cookie,
        body: String::from_utf8_lossy(&body).into_owned(),
    })
}

/// The fake's answer to `req`.
fn route(mode: Mode, req: &Req, s: &mut std::net::TcpStream) {
    let f = form_of(&req.body);
    let has = |c: &str| req.cookie.split("; ").any(|x| x == c);
    let path = req.path.split('?').next().unwrap_or("");
    match (req.method.as_str(), path) {
        ("GET", "/idp/startSSO.ping") => respond(
            s,
            302,
            &[
                ("location", "/idp/login"),
                ("set-cookie", "PF=abc123; Path=/; HttpOnly"),
            ],
            "",
        ),
        ("GET", "/idp/login") if has("PF=abc123") => respond(s, 200, &[], LOGIN_PAGE),
        ("POST", "/idp/AbCdE/resumeSAML20/idp/startSSO.ping") => {
            if !has("PF=abc123") {
                respond(s, 400, &[], "<title>no session</title>");
            } else if get(&f, "pf.pass") != PW || get(&f, "pf.username") != "me" {
                respond(s, 200, &[], LOGIN_PAGE);
            } else {
                let next = match mode {
                    Mode::Otp => "/idp/otp",
                    Mode::Odd => "/idp/odd",
                    _ => "/idp/pass/step",
                };
                respond(s, 302, &[("location", next)], "");
            }
        }
        ("GET", "/idp/otp") => respond(s, 200, &[], OTP_PAGE),
        ("GET", "/idp/odd") => respond(s, 200, &[], ODD_PAGE),
        ("GET", "/idp/pass/step") => respond(s, 200, &[], PASS_PAGE),
        ("POST", "/idp/final") => {
            if mode == Mode::Loop {
                // The same page again, posting to itself.
                respond(s, 200, &[], &PASS_PAGE.replace("../final", "/idp/final"));
            } else if req.path == "/idp/final?x=1&y=2"
                && get(&f, "RelayState") == "rs-1"
                && get(&f, "REF") == "ref/x<"
            {
                respond(s, 200, &[], &saml_page(&b64(SAML_XML)));
            } else {
                respond(s, 400, &[], "<title>bad relay</title>");
            }
        }
        ("POST", "/sts/") => {
            let ok = get(&f, "Action") == "AssumeRoleWithSAML"
                && get(&f, "Version") == "2011-06-15"
                && get(&f, "RoleArn") == ROLE_A
                && get(&f, "PrincipalArn") == "arn:aws:iam::111111111111:saml-provider/Ping"
                && get(&f, "SAMLAssertion") == b64(SAML_XML);
            if mode == Mode::StsError || !ok {
                respond(s, 400, &[], STS_DENIED);
            } else {
                let body = STS_OK.replace("DUR", get(&f, "DurationSeconds"));
                respond(s, 200, &[], &body);
            }
        }
        _ => respond(s, 404, &[], "<title>Not Found</title>"),
    }
}

/// A Ping + STS on loopback. Ping: `/idp/startSSO.ping` sets `PF` and
/// redirects to `/idp/login` (which wants it); the login posts to a
/// resume URL that checks the cookie and the password, then 302s to a
/// pass-through page whose form posts on to the SAMLResponse page. STS:
/// `POST /sts/`. Every request is logged.
fn fake(mode: Mode) -> Fake {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let log: Arc<Mutex<Vec<Req>>> = Arc::default();
    let l2 = log.clone();
    std::thread::spawn(move || {
        for conn in listener.incoming() {
            let Ok(mut s) = conn else { break };
            let log = l2.clone();
            std::thread::spawn(move || {
                if let Some(req) = read_req(&s) {
                    log.lock().unwrap().push(req.clone());
                    route(mode, &req, &mut s);
                }
            });
        }
    });
    Fake { base, log }
}

fn rt() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

fn profile(f: &Fake, pw: &str, extra: &[(&str, &str)]) -> CloudEnv {
    let mut env = vec![
        (
            LOGIN_URL.to_string(),
            format!(
                "{}/idp/startSSO.ping?PartnerSpId=urn:amazon:webservices",
                f.base
            ),
        ),
        ("CLOUD_USER".into(), "me".into()),
        ("CLOUD_PASSWORD".into(), pw.into()),
        ("CLOUD_ROLE".into(), "Admin".into()),
        ("AWS_REGION".into(), "eu-west-1".into()),
        (STS_ENDPOINT.into(), format!("{}/sts", f.base)),
    ];
    env.extend(extra.iter().map(|(k, v)| (k.to_string(), v.to_string())));
    CloudEnv::new("work", env, vec![])
}

fn login(env: &CloudEnv) -> Result<Creds, AuthError> {
    let src = crate::auth::source_for(env).unwrap();
    assert_eq!(
        (src.name(), src.label().as_str(), src.origin()),
        ("ping", "ping (CLOUD_LOGIN_URL)", Some("CLOUD_LOGIN_URL"))
    );
    rt().block_on(src.credentials(env))
}

/// The whole flow against the fake: the cookie rides along, the
/// pass-through page is followed, STS answers with the fake's expiry and
/// the assertion's SessionDuration; `CLOUD_TOKEN_TTL_MIN` wins over it.
#[test]
fn the_ping_flow_yields_credentials() {
    let f = fake(Mode::Ok);
    let env = profile(&f, PW, &[]);
    let c = login(&env).unwrap();
    assert_eq!(c.access_key_id, "ASIAPING");
    assert_eq!(c.secret_access_key, "sts-secret");
    assert_eq!(c.session_token.as_deref(), Some("tok-7200"));
    assert_eq!(c.kind, CredKind::Token);
    assert_eq!(c.region, "eu-west-1");
    assert_eq!(
        c.expires_at,
        crate::auth::command::parse_rfc3339("2030-01-02T03:04:05Z")
    );
    let log = f.log.lock().unwrap().clone();
    let paths: Vec<(&str, &str)> = log
        .iter()
        .map(|r| (r.method.as_str(), r.path.as_str()))
        .collect();
    assert_eq!(
        paths,
        [
            (
                "GET",
                "/idp/startSSO.ping?PartnerSpId=urn:amazon:webservices"
            ),
            ("GET", "/idp/login"),
            ("POST", "/idp/AbCdE/resumeSAML20/idp/startSSO.ping"),
            ("GET", "/idp/pass/step"),
            ("POST", "/idp/final?x=1&y=2"),
            ("POST", "/sts/"),
        ]
    );
    assert_eq!(log[0].cookie, "", "no cookie before the first answer");
    assert_eq!(
        log[1].cookie, "PF=abc123",
        "the redirect carried the cookie"
    );
    assert_eq!(log[2].cookie, "PF=abc123", "and the login POST");
    assert_eq!(log[3].body, "", "a 302 after a POST is a GET");
    assert_eq!(log[5].cookie, "", "STS gets no Ping cookie");
    let login_form = form_of(&log[2].body);
    assert_eq!(get(&login_form, "pf.ok"), "clicked");
    assert_eq!(get(&login_form, "pf.adapterId"), "HTMLFormAdapter");
    assert!(!format!("{c:?}").contains("sts-secret"));

    let c = login(&profile(&f, PW, &[("CLOUD_TOKEN_TTL_MIN", "30")])).unwrap();
    assert_eq!(c.session_token.as_deref(), Some("tok-1800"));
}

/// The error text, checked free of the password and the assertion.
fn fail_text(e: AuthError) -> String {
    let msg = e.to_string();
    assert!(
        !msg.contains("SECRET") && !msg.contains(&b64(SAML_XML)) && msg.is_ascii(),
        "{msg}"
    );
    assert!(!format!("{e:?}").contains("SECRET"));
    msg
}

#[test]
fn a_wrong_password_is_rejected() {
    let f = fake(Mode::Ok);
    let e = login(&profile(&f, "wrong-SECRET", &[])).unwrap_err();
    assert_eq!(
        e,
        AuthError::Failed("Ping rejected the login (user or password)".into())
    );
    fail_text(e);
}

#[test]
fn a_second_factor_page_is_named() {
    let f = fake(Mode::Otp);
    let msg = fail_text(login(&profile(&f, PW, &[])).unwrap_err());
    assert_eq!(
        msg,
        "credentials: Ping asks for a second factor (form fields: otp; page: Enter \
         Passcode) - not supported yet"
    );
}

#[test]
fn an_unknown_page_is_described() {
    let f = fake(Mode::Odd);
    let msg = fail_text(login(&profile(&f, PW, &[])).unwrap_err());
    assert_eq!(
        msg,
        "credentials: unexpected Ping page: Scheduled Maintenance, form fields: q"
    );
}

#[test]
fn the_hop_limit_stops_a_loop() {
    let f = fake(Mode::Loop);
    let msg = fail_text(login(&profile(&f, PW, &[])).unwrap_err());
    assert_eq!(
        msg,
        "credentials: Ping login stopped after 6 pass-through pages without a \
         SAMLResponse (last: Submit Form)"
    );
    let posts = f
        .log
        .lock()
        .unwrap()
        .iter()
        .filter(|r| r.path.starts_with("/idp/final"))
        .count();
    assert_eq!(posts, MAX_HOPS);
}

#[test]
fn an_sts_error_names_its_code() {
    let f = fake(Mode::StsError);
    let msg = fail_text(login(&profile(&f, PW, &[])).unwrap_err());
    assert_eq!(
        msg,
        "credentials: STS AssumeRoleWithSAML failed: AccessDenied: Not authorized to \
         perform sts:AssumeRoleWithSAML"
    );
    // A role the assertion doesn't offer: listed, nothing sent to STS.
    let f = fake(Mode::Ok);
    let msg = fail_text(login(&profile(&f, PW, &[("CLOUD_ROLE", "Nope")])).unwrap_err());
    assert_eq!(
        msg,
        "credentials: no role in the SAML assertion matches CLOUD_ROLE; offered: \
         111111111111/Admin, 222222222222/ReadOnly"
    );
    assert!(!f.log.lock().unwrap().iter().any(|r| r.path == "/sts/"));
}

#[test]
fn redirects_are_capped_and_inputs_checked() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for mut s in listener.incoming().flatten() {
            if read_req(&s).is_some() {
                respond(&mut s, 302, &[("location", "/again?SAMLRequest=zzz")], "");
            }
        }
    });
    let env = CloudEnv::new(
        "w",
        vec![
            (LOGIN_URL.into(), format!("{base}/start")),
            ("CLOUD_USER".into(), "me".into()),
            ("CLOUD_PASSWORD".into(), PW.into()),
            ("AWS_REGION".into(), "eu-west-1".into()),
        ],
        vec![],
    );
    let msg = fail_text(login(&env).unwrap_err());
    assert_eq!(
        msg,
        format!("credentials: Ping redirected more than 10 times (last: {base}/again)")
    );

    let partial = CloudEnv::new(
        "w",
        vec![
            (LOGIN_URL.into(), "https://sso.example/idp".into()),
            ("AWS_REGION".into(), "eu-west-1".into()),
            ("CLOUD_USER".into(), "me".into()),
        ],
        vec![],
    );
    assert_eq!(
        login(&partial).unwrap_err(),
        AuthError::NotConfigured(
            "set CLOUD_PASSWORD in the profile (CLOUD_LOGIN_URL uses it)".into()
        )
    );
    let mut bad = partial.clone();
    bad.env.push(("CLOUD_PASSWORD".into(), "x".into()));
    bad.env.push((LOGIN_URL.into(), "sso.example/idp".into()));
    assert!(matches!(
        login(&bad).unwrap_err(),
        AuthError::NotConfigured(m) if m.contains("https://")
    ));
}

#[test]
fn the_sts_endpoint_follows_the_region() {
    let e = CloudEnv::default();
    assert_eq!(
        sts_endpoint(&e, "eu-west-1").unwrap(),
        "https://sts.eu-west-1.amazonaws.com/"
    );
    assert_eq!(
        sts_endpoint(&e, "cn-north-1").unwrap(),
        "https://sts.cn-north-1.amazonaws.com.cn/"
    );
    assert_eq!(sts_endpoint(&e, "").unwrap(), "https://sts.amazonaws.com/");
    let o = CloudEnv::new(
        "x",
        vec![(STS_ENDPOINT.into(), "http://127.0.0.1:4566/".into())],
        vec![],
    );
    assert_eq!(
        sts_endpoint(&o, "eu-west-1").unwrap(),
        "http://127.0.0.1:4566/"
    );
}
