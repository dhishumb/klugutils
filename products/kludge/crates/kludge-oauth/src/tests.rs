use super::*;

fn map(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

/// A complete client-credentials preset `JWT`.
fn cc() -> BTreeMap<String, String> {
    map(&[
        ("JWT_OAUTH_URL", "https://auth.example.test/token"),
        ("JWT_OAUTH_CLIENT_ID", "client-a"),
        ("JWT_OAUTH_CLIENT_SECRET", "s3cret-a"),
    ])
}

/// A complete password preset `PWD` (no client secret).
fn pwd() -> BTreeMap<String, String> {
    map(&[
        ("PWD_OAUTH_HOST", "auth.example.test"),
        ("PWD_OAUTH_CLIENT_ID", "client-b"),
        ("PWD_OAUTH_USERNAME", "user-b"),
        ("PWD_OAUTH_PASSWORD", "pw-b"),
    ])
}

fn err(prefix: &str, m: &BTreeMap<String, String>) -> String {
    PresetConfig::from_profile(prefix, m)
        .unwrap_err()
        .to_string()
}

fn prefixes(m: &BTreeMap<String, String>) -> Vec<String> {
    discover(m).into_iter().map(|p| p.prefix).collect()
}

#[test]
fn discovery_finds_each_triggering_key_and_ignores_the_rest() {
    let m = map(&[
        ("A_OAUTH_CLIENT_ID", "x"),
        ("B_OAUTH_URL", "https://b.example.test/t"),
        ("C_OAUTH_HOST", "c.example.test"),
        // Empty / blank values don't count.
        ("D_OAUTH_CLIENT_ID", ""),
        ("E_OAUTH_URL", "   "),
        // Other suffixes alone don't make a preset.
        ("F_OAUTH_SCOPE", "read"),
        ("G_OAUTH_TOKEN_PATH", "/t"),
        ("G_OAUTH_NAME", "Gee"),
        // Not a valid prefix.
        ("lower_OAUTH_URL", "https://x.example.test"),
        ("BAD-ONE_OAUTH_URL", "https://x.example.test"),
        ("_OAUTH_URL", "https://x.example.test"),
        // Unrelated.
        ("API_URL", "https://api.example.test"),
        ("H_OAUTH_URLX", "https://x.example.test"),
    ]);
    assert_eq!(prefixes(&m), ["A", "B", "C"]);
    // A prefix with several triggers is found once.
    let mut m2 = cc();
    m2.insert("JWT_OAUTH_HOST".into(), "h.example.test".into());
    assert_eq!(prefixes(&m2), ["JWT"]);
    assert!(discover(&BTreeMap::new()).is_empty());
}

#[test]
fn discovery_orders_by_order_then_name() {
    let m = map(&[
        ("ZED_OAUTH_CLIENT_ID", "x"),
        ("ALPHA_OAUTH_CLIENT_ID", "x"),
        ("MID_OAUTH_CLIENT_ID", "x"),
        ("MID_OAUTH_ORDER", "2"),
        ("LAST_OAUTH_CLIENT_ID", "x"),
        ("LAST_OAUTH_ORDER", "10"),
        ("FIRST_OAUTH_CLIENT_ID", "x"),
        ("FIRST_OAUTH_ORDER", "-1"),
        // Unreadable order = absent.
        ("BETA_OAUTH_CLIENT_ID", "x"),
        ("BETA_OAUTH_ORDER", "soon"),
    ]);
    assert_eq!(
        prefixes(&m),
        ["FIRST", "MID", "LAST", "ALPHA", "BETA", "ZED"]
    );
    // Without an order, by display name (NAME overrides it).
    let m = map(&[
        ("AAA_OAUTH_CLIENT_ID", "x"),
        ("AAA_OAUTH_NAME", "zulu"),
        ("BBB_OAUTH_CLIENT_ID", "x"),
    ]);
    assert_eq!(prefixes(&m), ["BBB", "AAA"]);
    assert_eq!(discover(&m)[1].name, "zulu");
}

#[test]
fn the_display_name_rule() {
    for (p, want) in [
        ("AZURE", "Azure"),
        ("SAIFR", "Saifr"),
        ("XTRAC", "Xtrac"),
        ("B2B", "B2B"),
        ("DX", "DX"),
        ("ESG", "ESG"),
        ("JWT", "JWT"),
        ("API2X", "API2X"),
        ("MY_SERVICE", "MY Service"),
        ("ORDERS_V2", "Orders V2"),
    ] {
        assert_eq!(title_case(p), want, "{p}");
    }
    let m = map(&[("AZURE_OAUTH_NAME", " Azure AD ")]);
    assert_eq!(display_name("AZURE", &m), "Azure AD");
    assert_eq!(display_name("AZURE", &BTreeMap::new()), "Azure");
    assert_eq!(normalize_prefix("Azure").as_deref(), Some("AZURE"));
    assert_eq!(normalize_prefix("my api"), None);
}

#[test]
fn client_credentials_with_defaults() {
    let c = PresetConfig::from_profile("JWT", &cc()).unwrap();
    assert_eq!(c.prefix(), "JWT");
    assert_eq!(c.name(), "JWT");
    assert_eq!(c.grant(), Grant::ClientCredentials);
    assert_eq!(c.payload(), Payload::Form);
    assert_eq!(c.url(), "https://auth.example.test/token");
    assert_eq!(c.scope(), "");
    assert_eq!(c.ttl_secs(), 3600);
    let r = c.request();
    assert_eq!(r.method, "POST");
    assert!(r.headers.contains(&(
        "Content-Type".into(),
        "application/x-www-form-urlencoded".into()
    )));
    assert_eq!(
        r.body,
        "grant_type=client_credentials&client_id=client-a&client_secret=s3cret-a"
    );
    // Any case finds it.
    assert_eq!(
        PresetConfig::from_profile("jwt", &cc()).unwrap().prefix(),
        "JWT"
    );
}

#[test]
fn password_grant_with_defaults_and_overrides() {
    let c = PresetConfig::from_profile("PWD", &pwd()).unwrap();
    assert_eq!(c.grant(), Grant::Password, "USERNAME + PASSWORD imply it");
    assert_eq!(c.url(), "https://auth.example.test/oauth2/token");
    assert_eq!(
        c.request().body,
        "grant_type=password&username=user-b&password=pw-b&client_id=client-b"
    );
    // With a secret, scope and audience.
    let mut m = pwd();
    m.insert("PWD_OAUTH_CLIENT_SECRET".into(), "s3cret-b".into());
    m.insert("PWD_OAUTH_SCOPE".into(), "openid".into());
    m.insert("PWD_OAUTH_AUDIENCE".into(), "api".into());
    assert_eq!(
        PresetConfig::from_profile("PWD", &m)
            .unwrap()
            .request()
            .body,
        "grant_type=password&username=user-b&password=pw-b&client_id=client-b\
         &client_secret=s3cret-b&scope=openid&audience=api"
    );
    // An explicit GRANT wins over the implication.
    m.insert("PWD_OAUTH_GRANT".into(), "client_credentials".into());
    let c = PresetConfig::from_profile("PWD", &m).unwrap();
    assert_eq!(c.grant(), Grant::ClientCredentials);
    assert!(!c.request().body.contains("username"));
    // And the other way: an explicit password grant.
    let mut m = cc();
    m.insert("JWT_OAUTH_GRANT".into(), "Password".into());
    assert_eq!(err("JWT", &m), "set JWT_OAUTH_USERNAME in the HTTP profile");
}

#[test]
fn the_url_beats_host_and_path_and_hosts_keep_their_scheme() {
    let mut m = map(&[
        ("JWT_OAUTH_HOST", "https://host.example.test/"),
        ("JWT_OAUTH_TOKEN_PATH", "/custom/token"),
        ("JWT_OAUTH_CLIENT_ID", "c"),
        ("JWT_OAUTH_CLIENT_SECRET", "s"),
    ]);
    let url = |m: &BTreeMap<String, String>| {
        PresetConfig::from_profile("JWT", m)
            .unwrap()
            .url()
            .to_string()
    };
    assert_eq!(url(&m), "https://host.example.test/custom/token");
    m.remove("JWT_OAUTH_TOKEN_PATH");
    assert_eq!(url(&m), "https://host.example.test/oauth2/token");
    m.insert("JWT_OAUTH_HOST".into(), "http://127.0.0.1:9".into());
    assert_eq!(url(&m), "http://127.0.0.1:9/oauth2/token", "scheme kept");
    m.insert("JWT_OAUTH_HOST".into(), "bare.example.test".into());
    assert_eq!(url(&m), "https://bare.example.test/oauth2/token");
    m.insert("JWT_OAUTH_URL".into(), "http://127.0.0.1:9/full".into());
    assert_eq!(url(&m), "http://127.0.0.1:9/full", "the URL wins");
}

#[test]
fn form_and_json_payloads_and_the_refresh_body() {
    let mut m = cc();
    m.insert("JWT_OAUTH_SCOPE".into(), "a b&c".into());
    let r = PresetConfig::from_profile("JWT", &m).unwrap().request();
    assert!(r.body.ends_with("scope=a+b%26c"), "{}", r.body);

    m.insert("JWT_OAUTH_PAYLOAD".into(), "JSON".into());
    m.insert("JWT_OAUTH_EXTRA".into(), "tenant=t1".into());
    let c = PresetConfig::from_profile("JWT", &m).unwrap();
    assert_eq!(c.payload(), Payload::Json);
    let r = c.request();
    assert!(
        r.headers
            .contains(&("Content-Type".into(), "application/json".into()))
    );
    let v: serde_json::Value = serde_json::from_str(&r.body).unwrap();
    assert_eq!(
        v,
        serde_json::json!({
            "grant_type": "client_credentials",
            "client_id": "client-a",
            "client_secret": "s3cret-a",
            "scope": "a b&c",
            "tenant": "t1",
        })
    );
    m.insert("JWT_OAUTH_PAYLOAD".into(), "form".into());
    let c = PresetConfig::from_profile("JWT", &m).unwrap();
    assert_eq!(c.payload(), Payload::Form);
    assert!(
        c.refresh_request("r-1")
            .body
            .starts_with("grant_type=refresh_token&refresh_token=r-1&client_id=client-a")
    );
}

#[test]
fn extra_fields_parse_with_escapes_and_profile_keys() {
    let mut m = cc();
    m.insert("SHARED_TENANT".into(), "tenant-7".into());
    m.insert(
        "JWT_OAUTH_EXTRA".into(),
        r" resource = api://x , list=a\,b,, tenant={{SHARED_TENANT}},mixed=pre-{{ SHARED_TENANT }}"
            .into(),
    );
    let c = PresetConfig::from_profile("JWT", &m).unwrap();
    let body = c.request().body;
    assert!(
        body.ends_with("&resource=api%3A%2F%2Fx&list=a%2Cb&tenant=tenant-7&mixed=pre-tenant-7"),
        "{body}"
    );
    // A `{{KEY}}` naming an absent key asks for that key.
    m.insert("JWT_OAUTH_EXTRA".into(), "t={{NOPE}}".into());
    assert_eq!(err("JWT", &m), "set NOPE in the HTTP profile");
    // An item with no `=` (or no key) is malformed.
    for bad in ["justtext", "=v", "a=1,b"] {
        m.insert("JWT_OAUTH_EXTRA".into(), bad.into());
        assert_eq!(
            err("JWT", &m),
            "set JWT_OAUTH_EXTRA to k=v,k2=v2 in the HTTP profile",
            "{bad}"
        );
    }
}

#[test]
fn ttl_fills_a_missing_expires_in() {
    let mut m = cc();
    m.insert("JWT_OAUTH_TTL_SECS".into(), "900".into());
    let c = PresetConfig::from_profile("JWT", &m).unwrap();
    let t = c.parse_response(br#"{"access_token":"tok"}"#).unwrap();
    assert_eq!(t.expires_in, Some(900));
    let t = c
        .parse_response(br#"{"access_token":"tok","expires_in":120}"#)
        .unwrap();
    assert_eq!(t.expires_in, Some(120));
    m.insert("JWT_OAUTH_TTL_SECS".into(), "an hour".into());
    assert_eq!(
        err("JWT", &m),
        "set JWT_OAUTH_TTL_SECS to a number of seconds in the HTTP profile"
    );
}

#[test]
fn every_missing_key_names_itself() {
    // client credentials: CLIENT_ID, URL, CLIENT_SECRET - absent and blank.
    for (k, want) in [
        ("JWT_OAUTH_CLIENT_ID", "JWT_OAUTH_CLIENT_ID"),
        ("JWT_OAUTH_URL", "JWT_OAUTH_URL"),
        ("JWT_OAUTH_CLIENT_SECRET", "JWT_OAUTH_CLIENT_SECRET"),
    ] {
        for blank in [false, true] {
            let mut m = cc();
            if blank {
                m.insert(k.into(), "  ".into());
            } else {
                m.remove(k);
            }
            assert_eq!(
                err("JWT", &m),
                format!("set {want} in the HTTP profile"),
                "{k}"
            );
        }
    }
    // password: USERNAME / PASSWORD (with GRANT so the implication holds).
    for k in ["PWD_OAUTH_USERNAME", "PWD_OAUTH_PASSWORD"] {
        let mut m = pwd();
        m.insert("PWD_OAUTH_GRANT".into(), "password".into());
        m.remove(k);
        assert_eq!(err("PWD", &m), format!("set {k} in the HTTP profile"));
    }
    // Without GRANT, half a user means client credentials: the secret.
    let mut m = pwd();
    m.remove("PWD_OAUTH_PASSWORD");
    assert_eq!(
        err("PWD", &m),
        "set PWD_OAUTH_CLIENT_SECRET in the HTTP profile"
    );
    // CLIENT_ID comes first, even with no URL either.
    assert_eq!(
        err("AZURE", &map(&[("AZURE_OAUTH_HOST", "a.example.test")])),
        "set AZURE_OAUTH_CLIENT_ID in the HTTP profile"
    );
    assert_eq!(
        err("AZURE", &BTreeMap::new()),
        "set AZURE_OAUTH_CLIENT_ID in the HTTP profile"
    );
    // Not a prefix at all.
    assert_eq!(
        err("my api", &BTreeMap::new()),
        "no token preset named `my api`"
    );
    let e = PresetConfig::from_profile("JWT", &BTreeMap::new()).unwrap_err();
    assert_eq!(e.key(), "JWT_OAUTH_CLIENT_ID");
}

#[test]
fn bad_grant_and_payload_name_their_key() {
    let mut m = cc();
    m.insert("JWT_OAUTH_GRANT".into(), "authorization_code".into());
    let e = err("JWT", &m);
    assert_eq!(
        e,
        "set JWT_OAUTH_GRANT to client_credentials or password in the HTTP profile"
    );
    assert!(!e.contains("authorization_code"), "never the value");
    let mut m = cc();
    m.insert("JWT_OAUTH_PAYLOAD".into(), "xml".into());
    assert_eq!(
        err("JWT", &m),
        "set JWT_OAUTH_PAYLOAD to form or json in the HTTP profile"
    );
}

#[test]
fn responses_parse_and_errors_never_quote_the_body() {
    let c = PresetConfig::from_profile("JWT", &cc()).unwrap();
    let t = c
        .parse_response(br#"{"access_token":"tok","expires_in":120,"refresh_token":"r"}"#)
        .unwrap();
    assert_eq!(t.access_token, "tok");
    assert_eq!(t.expires_in, Some(120));
    assert_eq!(t.refresh_token.as_deref(), Some("r"));
    let t = c
        .parse_response(br#"{"access_token":"tok","token_type":"Bearer"}"#)
        .unwrap();
    assert_eq!(t.expires_in, Some(3600), "the default TTL");
    assert_eq!(t.refresh_token, None);
    let raw = parse_token_response(br#"{"access_token":"tok","expires_in":"90"}"#).unwrap();
    assert_eq!(raw.expires_in, Some(90));
    let e = parse_token_response(b"<html>secret-ish</html>").unwrap_err();
    assert!(!e.contains("secret-ish"), "{e}");
    let e = parse_token_response(br#"{"token":"x"}"#).unwrap_err();
    assert_eq!(e, "token response has no access_token");
    let e = parse_token_response(br#"{"error":"invalid_client","error_description":"bad"}"#)
        .unwrap_err();
    assert_eq!(e, "token endpoint: invalid_client: bad");
    let t =
        parse_token_response(br#"{"access_token":"tok-xyz","refresh_token":"ref-xyz"}"#).unwrap();
    let d = format!("{t:?}");
    assert!(!d.contains("tok-xyz") && !d.contains("ref-xyz"), "{d}");
}

#[test]
fn the_cache_key_differs_for_any_input_and_is_stable_otherwise() {
    let mut base = pwd();
    for (k, v) in [
        ("PWD_OAUTH_CLIENT_SECRET", "s3cret-b"),
        ("PWD_OAUTH_SCOPE", "openid"),
        ("PWD_OAUTH_AUDIENCE", "api"),
        ("PWD_OAUTH_EXTRA", "tenant=t1"),
        ("PWD_OAUTH_TTL_SECS", "900"),
    ] {
        base.insert(k.into(), v.into());
    }
    let key =
        |m: &BTreeMap<String, String>| PresetConfig::from_profile("PWD", m).unwrap().cache_key();
    let k0 = key(&base);
    assert!(k0.starts_with("preset:PWD:"), "{k0}");
    assert_eq!(k0, key(&base.clone()), "stable");
    // An unrelated key, or the display name, does not change it.
    let mut other = base.clone();
    other.insert("UNRELATED".into(), "x".into());
    other.insert("PWD_OAUTH_NAME".into(), "Pretty".into());
    other.insert("PWD_OAUTH_ORDER".into(), "3".into());
    assert_eq!(key(&other), k0);
    for k in [
        "HOST",
        "CLIENT_ID",
        "CLIENT_SECRET",
        "SCOPE",
        "USERNAME",
        "PASSWORD",
        "AUDIENCE",
        "EXTRA",
        "TTL_SECS",
    ] {
        let mut m = base.clone();
        let full = format!("PWD_OAUTH_{k}");
        let v = m.get(&full).cloned().unwrap();
        let changed = if k == "TTL_SECS" {
            "901".to_string()
        } else {
            format!("{v}0")
        };
        m.insert(full, changed);
        assert_ne!(key(&m), k0, "{k}");
    }
    let mut m = base.clone();
    m.insert("PWD_OAUTH_TOKEN_PATH".into(), "/other".into());
    assert_ne!(key(&m), k0, "TOKEN_PATH");
    let mut m = base.clone();
    m.insert("PWD_OAUTH_PAYLOAD".into(), "json".into());
    assert_ne!(key(&m), k0, "PAYLOAD");
    // EXTRA through a `{{KEY}}` follows the key's value.
    let mut m = base.clone();
    m.insert("PWD_OAUTH_EXTRA".into(), "tenant={{T}}".into());
    m.insert("T".into(), "t1".into());
    let a = key(&m);
    m.insert("T".into(), "t2".into());
    assert_ne!(key(&m), a);
    // Two prefixes with the same inputs never share one.
    let other: BTreeMap<String, String> = base
        .iter()
        .map(|(k, v)| (k.replacen("PWD_", "OTHER_", 1), v.clone()))
        .collect();
    let k2 = PresetConfig::from_profile("OTHER", &other)
        .unwrap()
        .cache_key();
    assert_ne!(k0.split(':').nth(2), k2.split(':').nth(2));
}

#[test]
fn debug_and_scrub_hide_the_secrets() {
    let mut m = pwd();
    m.insert("PWD_OAUTH_CLIENT_SECRET".into(), "s3cret-b".into());
    m.insert("PWD_OAUTH_EXTRA".into(), "assertion={{ASSERT}}".into());
    m.insert("ASSERT".into(), "xa-hidden".into());
    let c = PresetConfig::from_profile("PWD", &m).unwrap();
    let d = format!("{c:?} {:?}", c.request());
    for s in ["s3cret-b", "pw-b", "xa-hidden"] {
        assert!(!d.contains(s), "{s} in {d}");
    }
    assert!(d.contains("assertion"), "the extra key shows: {d}");
    assert!(!c.cache_key().contains("s3cret-b"));
    assert_eq!(
        c.scrub("bad secret s3cret-b for pw-b with xa-hidden"),
        "bad secret ******** for ******** with ********"
    );
    let e = PresetConfig::from_profile("PWD", &{
        let mut m = m.clone();
        m.insert("PWD_OAUTH_GRANT".into(), "pw-b".into());
        m
    })
    .unwrap_err();
    assert!(!format!("{e} {e:?}").contains("pw-b"));
}

/// One endpoint and client in `B2B`, two service accounts extending it.
fn accounts() -> BTreeMap<String, String> {
    map(&[
        ("B2B_OAUTH_URL", "https://login.example.test/oauth2/token"),
        ("B2B_OAUTH_CLIENT_ID", "app"),
        ("B2B_OAUTH_SCOPE", "api"),
        ("B2B_ADMIN_OAUTH_EXTENDS", "B2B"),
        ("B2B_ADMIN_OAUTH_USERNAME", "svc-admin"),
        ("B2B_ADMIN_OAUTH_PASSWORD", "pw-admin"),
        ("B2B_READER_OAUTH_EXTENDS", "b2b"),
        ("B2B_READER_OAUTH_USERNAME", "svc-reader"),
        ("B2B_READER_OAUTH_PASSWORD", "pw-reader"),
    ])
}

#[test]
fn extends_discovers_the_accounts_and_hides_a_template_base() {
    let m = accounts();
    let found = discover(&m);
    let names: Vec<&str> = found.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(
        names,
        ["B2B Admin", "B2B Reader"],
        "the template base is hidden"
    );
    assert_eq!(prefixes(&m), ["B2B_ADMIN", "B2B_READER"]);
    // EXTENDS alone triggers: a child with no trigger key of its own.
    assert!(!m.contains_key("B2B_ADMIN_OAUTH_CLIENT_ID"));
    // A base that is a complete account itself stays.
    let mut m2 = m.clone();
    m2.insert("B2B_OAUTH_USERNAME".into(), "svc-main".into());
    m2.insert("B2B_OAUTH_PASSWORD".into(), "pw-main".into());
    assert_eq!(prefixes(&m2), ["B2B", "B2B_ADMIN", "B2B_READER"]);
    // A base no one extends is listed even when incomplete (as before).
    let m3 = map(&[("B2B_OAUTH_URL", "https://x.example.test")]);
    assert_eq!(prefixes(&m3), ["B2B"]);
    // A blank EXTENDS names no base (and triggers nothing).
    let mut m4 = m3.clone();
    m4.insert("OTHER_OAUTH_EXTENDS".into(), "  ".into());
    assert_eq!(prefixes(&m4), ["B2B"]);
    // A base with a bad value (Invalid, not Missing) stays, so the error shows.
    let mut m5 = m.clone();
    m5.insert("B2B_OAUTH_GRANT".into(), "implicit".into());
    assert_eq!(prefixes(&m5), ["B2B", "B2B_ADMIN", "B2B_READER"]);
    // A cycle: both stay listed (each resolves to the cycle error) rather
    // than vanishing.
    let m6 = map(&[
        ("A_OAUTH_EXTENDS", "B"),
        ("B_OAUTH_EXTENDS", "A"),
        ("B_OAUTH_CLIENT_ID", "c"),
    ]);
    assert_eq!(prefixes(&m6), ["A", "B"]);
    // Self-extension is not "another preset names it": listed.
    let m7 = map(&[("S_OAUTH_EXTENDS", "S"), ("S_OAUTH_CLIENT_ID", "c")]);
    assert_eq!(prefixes(&m7), ["S"]);
    // A middle link that is complete stays; the template root goes.
    let mut m8 = m.clone();
    m8.insert("B2B_ADMIN_RO_OAUTH_EXTENDS".into(), "B2B_ADMIN".into());
    m8.insert("B2B_ADMIN_RO_OAUTH_SCOPE".into(), "api.read".into());
    assert_eq!(prefixes(&m8), ["B2B_ADMIN", "B2B_ADMIN_RO", "B2B_READER"]);
    // ORDER sorts children as it does any preset.
    let mut m9 = m.clone();
    m9.insert("B2B_READER_OAUTH_ORDER".into(), "1".into());
    assert_eq!(prefixes(&m9), ["B2B_READER", "B2B_ADMIN"]);
}

#[test]
fn an_account_inherits_the_endpoint_and_client() {
    let m = accounts();
    let a = PresetConfig::from_profile("B2B_ADMIN", &m).unwrap();
    assert_eq!(a.prefix(), "B2B_ADMIN");
    assert_eq!(a.name(), "B2B Admin");
    assert_eq!(a.url(), "https://login.example.test/oauth2/token");
    assert_eq!(a.scope(), "api");
    assert_eq!(a.grant(), Grant::Password);
    assert_eq!(
        a.request().body,
        "grant_type=password&username=svc-admin&password=pw-admin&client_id=app&scope=api"
    );
    let r = PresetConfig::from_profile("b2b_reader", &m).unwrap();
    assert!(
        r.request()
            .body
            .contains("username=svc-reader&password=pw-reader")
    );
    // The template base alone misses its credentials.
    assert_eq!(
        err("B2B", &m),
        "set B2B_OAUTH_CLIENT_SECRET in the HTTP profile"
    );
}

#[test]
fn every_suffix_class_is_inherited_and_an_own_value_wins() {
    // Everything on the base, a child with only EXTENDS.
    let base = map(&[
        ("BASE_OAUTH_HOST", "auth.example.test"),
        ("BASE_OAUTH_TOKEN_PATH", "/custom"),
        ("BASE_OAUTH_CLIENT_ID", "cid"),
        ("BASE_OAUTH_CLIENT_SECRET", "csec"),
        ("BASE_OAUTH_GRANT", "password"),
        ("BASE_OAUTH_PAYLOAD", "json"),
        ("BASE_OAUTH_USERNAME", "u"),
        ("BASE_OAUTH_PASSWORD", "p"),
        ("BASE_OAUTH_SCOPE", "sc"),
        ("BASE_OAUTH_AUDIENCE", "aud"),
        ("BASE_OAUTH_EXTRA", "tenant=t1"),
        ("BASE_OAUTH_TTL_SECS", "900"),
        ("KID_OAUTH_EXTENDS", "BASE"),
    ]);
    let b = PresetConfig::from_profile("BASE", &base).unwrap();
    let k = PresetConfig::from_profile("KID", &base).unwrap();
    assert_eq!(k.url(), "https://auth.example.test/custom");
    assert_eq!(k.grant(), Grant::Password);
    assert_eq!(k.payload(), Payload::Json);
    assert_eq!(k.ttl_secs(), 900);
    assert_eq!(k.request(), b.request(), "every body field inherited");
    // A URL on the base beats the HOST it also gives.
    let mut m = base.clone();
    m.insert("BASE_OAUTH_URL".into(), "https://u.example.test/t".into());
    assert_eq!(
        PresetConfig::from_profile("KID", &m).unwrap().url(),
        "https://u.example.test/t"
    );
    // Each own value beats the inherited one; a blank own one falls
    // through to the base.
    let hash = |c: &PresetConfig| c.cache_key().split(':').nth(2).unwrap().to_string();
    for (suffix, own) in [
        ("HOST", "own.example.test"),
        ("TOKEN_PATH", "/own"),
        ("CLIENT_ID", "own-cid"),
        ("CLIENT_SECRET", "own-sec"),
        ("PAYLOAD", "form"),
        ("USERNAME", "own-u"),
        ("PASSWORD", "own-p"),
        ("SCOPE", "own-sc"),
        ("AUDIENCE", "own-aud"),
        ("EXTRA", "tenant=own"),
        ("TTL_SECS", "60"),
        ("GRANT", "client_credentials"),
    ] {
        let mut m = base.clone();
        m.insert(format!("KID_OAUTH_{suffix}"), own.into());
        let c = PresetConfig::from_profile("KID", &m).unwrap();
        assert_ne!(hash(&c), hash(&k), "{suffix}");
        let body = c.request().body;
        match suffix {
            "HOST" => assert_eq!(c.url(), "https://own.example.test/custom"),
            "TOKEN_PATH" => assert_eq!(c.url(), "https://auth.example.test/own"),
            "PAYLOAD" => assert_eq!(c.payload(), Payload::Form),
            "TTL_SECS" => assert_eq!(c.ttl_secs(), 60),
            "GRANT" => assert_eq!(c.grant(), Grant::ClientCredentials),
            "EXTRA" => assert!(body.contains(r#""tenant":"own""#), "{body}"),
            _ => assert!(body.contains(own), "{suffix}: {body}"),
        }
        m.insert(format!("KID_OAUTH_{suffix}"), "   ".into());
        assert_eq!(
            PresetConfig::from_profile("KID", &m).unwrap(),
            k,
            "{suffix} blank"
        );
    }
}

#[test]
fn name_and_order_are_not_inherited() {
    let mut m = accounts();
    m.insert("B2B_OAUTH_NAME".into(), "Login".into());
    m.insert("B2B_OAUTH_ORDER".into(), "1".into());
    m.insert("B2B_READER_OAUTH_ORDER".into(), "2".into());
    let a = PresetConfig::from_profile("B2B_ADMIN", &m).unwrap();
    assert_eq!(a.name(), "B2B Admin");
    assert_eq!(display_name("B2B_ADMIN", &m), "B2B Admin");
    // B2B is hidden; B2B_ADMIN did not take its ORDER 1, so the ordered
    // reader comes first.
    assert_eq!(prefixes(&m), ["B2B_READER", "B2B_ADMIN"]);
    m.insert("B2B_ADMIN_OAUTH_NAME".into(), "Admin".into());
    assert_eq!(
        PresetConfig::from_profile("B2B_ADMIN", &m).unwrap().name(),
        "Admin"
    );
}

#[test]
fn a_chain_of_three_takes_the_nearest_value() {
    let m = map(&[
        ("ROOT_OAUTH_URL", "https://root.example.test/t"),
        ("ROOT_OAUTH_CLIENT_ID", "root-c"),
        ("ROOT_OAUTH_CLIENT_SECRET", "root-s"),
        ("ROOT_OAUTH_SCOPE", "root-scope"),
        ("MID_OAUTH_EXTENDS", "ROOT"),
        ("MID_OAUTH_SCOPE", "mid-scope"),
        ("MID_OAUTH_AUDIENCE", "mid-aud"),
        ("LEAF_OAUTH_EXTENDS", "MID"),
        ("LEAF_OAUTH_AUDIENCE", "leaf-aud"),
    ]);
    let c = PresetConfig::from_profile("LEAF", &m).unwrap();
    assert_eq!(c.url(), "https://root.example.test/t");
    assert_eq!(c.scope(), "mid-scope");
    assert_eq!(
        c.request().body,
        "grant_type=client_credentials&client_id=root-c&client_secret=root-s\
         &scope=mid-scope&audience=leaf-aud"
    );
}

#[test]
fn cycles_depth_and_bad_targets_name_the_extends_key() {
    let cycle = "a preset that does not extend back to it";
    // Self.
    let m = map(&[("S_OAUTH_EXTENDS", "S"), ("S_OAUTH_CLIENT_ID", "c")]);
    assert_eq!(
        err("S", &m),
        format!("set S_OAUTH_EXTENDS to {cycle} in the HTTP profile")
    );
    // A -> B -> A: the key that closes the loop.
    let m = map(&[("A_OAUTH_EXTENDS", "B"), ("B_OAUTH_EXTENDS", "a")]);
    assert_eq!(
        err("A", &m),
        format!("set B_OAUTH_EXTENDS to {cycle} in the HTTP profile")
    );
    assert_eq!(
        err("B", &m),
        format!("set A_OAUTH_EXTENDS to {cycle} in the HTTP profile")
    );
    // Depth: 8 hops resolve, a 9th is refused.
    let mut m = map(&[
        ("P8_OAUTH_URL", "https://x.example.test/t"),
        ("P8_OAUTH_CLIENT_ID", "c"),
        ("P8_OAUTH_CLIENT_SECRET", "s"),
    ]);
    for i in 0..8 {
        m.insert(format!("P{i}_OAUTH_EXTENDS"), format!("P{}", i + 1));
    }
    assert_eq!(
        PresetConfig::from_profile("P0", &m).unwrap().url(),
        "https://x.example.test/t"
    );
    m.insert("P8_OAUTH_EXTENDS".into(), "P9".into());
    m.insert("P9_OAUTH_CLIENT_ID".into(), "c9".into());
    assert_eq!(
        err("P0", &m),
        format!("set P8_OAUTH_EXTENDS to {cycle} in the HTTP profile")
    );
    assert!(
        PresetConfig::from_profile("P1", &m).is_ok(),
        "8 hops from P1"
    );
    // Not a prefix.
    let m = map(&[
        ("B2B_ADMIN_OAUTH_EXTENDS", "b2b base"),
        ("B2B_ADMIN_OAUTH_CLIENT_ID", "c"),
    ]);
    let e = PresetConfig::from_profile("B2B_ADMIN", &m).unwrap_err();
    assert_eq!(
        e,
        PresetError::Invalid {
            preset: "B2B_ADMIN".into(),
            key: "B2B_ADMIN_OAUTH_EXTENDS".into(),
            expected: "a preset prefix",
        }
    );
    assert_eq!(
        e.to_string(),
        "set B2B_ADMIN_OAUTH_EXTENDS to a preset prefix in the HTTP profile"
    );
    assert!(!e.to_string().contains("b2b base"), "never the value");
    // EXTENDS is checked before CLIENT_ID.
    let m = map(&[("X_OAUTH_EXTENDS", "x-y")]);
    assert_eq!(
        err("X", &m),
        "set X_OAUTH_EXTENDS to a preset prefix in the HTTP profile"
    );
    // A base that defines nothing: the child's own key is asked for.
    let m = map(&[("X_OAUTH_EXTENDS", "NOWHERE")]);
    assert_eq!(err("X", &m), "set X_OAUTH_CLIENT_ID in the HTTP profile");
}

#[test]
fn errors_name_the_childs_key_never_the_base() {
    let mut m = accounts();
    m.remove("B2B_ADMIN_OAUTH_PASSWORD");
    m.insert("B2B_OAUTH_GRANT".into(), "password".into());
    assert_eq!(
        err("B2B_ADMIN", &m),
        "set B2B_ADMIN_OAUTH_PASSWORD in the HTTP profile"
    );
    let mut m = accounts();
    m.remove("B2B_OAUTH_CLIENT_ID");
    assert_eq!(
        err("B2B_ADMIN", &m),
        "set B2B_ADMIN_OAUTH_CLIENT_ID in the HTTP profile"
    );
    m.insert("B2B_OAUTH_CLIENT_ID".into(), "app".into());
    m.remove("B2B_OAUTH_URL");
    assert_eq!(
        err("B2B_ADMIN", &m),
        "set B2B_ADMIN_OAUTH_URL in the HTTP profile"
    );
    let mut m = accounts();
    m.insert("B2B_OAUTH_PAYLOAD".into(), "xml".into());
    assert_eq!(
        err("B2B_READER", &m),
        "set B2B_READER_OAUTH_PAYLOAD to form or json in the HTTP profile"
    );
    let mut m = accounts();
    m.insert("B2B_OAUTH_TTL_SECS".into(), "soon".into());
    assert_eq!(
        err("B2B_READER", &m),
        "set B2B_READER_OAUTH_TTL_SECS to a number of seconds in the HTTP profile"
    );
}

#[test]
fn an_inherited_extra_resolves_chain_keys_for_the_child() {
    let mut m = accounts();
    m.insert("TENANT".into(), "t-7".into());
    m.insert("OTHER_OAUTH_USERNAME".into(), "someone".into());
    m.insert(
        "B2B_OAUTH_EXTRA".into(),
        "user={{B2B_OAUTH_USERNAME}},me={{B2B_ADMIN_OAUTH_USERNAME}},\
         t={{TENANT}},other={{OTHER_OAUTH_USERNAME}}"
            .into(),
    );
    // The base's key means the resolving preset's USERNAME, the child's
    // own key too; a key outside the chain is read as it stands.
    let body = PresetConfig::from_profile("B2B_ADMIN", &m)
        .unwrap()
        .request()
        .body;
    assert!(
        body.ends_with("&user=svc-admin&me=svc-admin&t=t-7&other=someone"),
        "{body}"
    );
    // B2B_ADMIN is not in the reader's chain: a plain read of the map.
    let body = PresetConfig::from_profile("B2B_READER", &m)
        .unwrap()
        .request()
        .body;
    assert!(
        body.ends_with("&user=svc-reader&me=svc-admin&t=t-7&other=someone"),
        "{body}"
    );
    // A chain key the preset can't resolve asks for the child's key.
    m.insert(
        "B2B_OAUTH_EXTRA".into(),
        "aud={{B2B_OAUTH_AUDIENCE}}".into(),
    );
    assert_eq!(
        err("B2B_ADMIN", &m),
        "set B2B_ADMIN_OAUTH_AUDIENCE in the HTTP profile"
    );
    // Through the lookup: the child's own value first, else the base's.
    m.insert("B2B_OAUTH_AUDIENCE".into(), "base-aud".into());
    m.insert("B2B_READER_OAUTH_AUDIENCE".into(), "reader-aud".into());
    let body = |p: &str, m: &BTreeMap<String, String>| {
        PresetConfig::from_profile(p, m).unwrap().request().body
    };
    assert!(body("B2B_ADMIN", &m).ends_with("&aud=base-aud"));
    assert!(body("B2B_READER", &m).ends_with("&aud=reader-aud"));
    // A non-chain key that is absent asks for that key, as before.
    m.insert("B2B_OAUTH_EXTRA".into(), "x={{NOPE_OAUTH_URL}}".into());
    assert_eq!(
        err("B2B_ADMIN", &m),
        "set NOPE_OAUTH_URL in the HTTP profile"
    );
}

#[test]
fn accounts_get_their_own_cache_keys() {
    let m = accounts();
    let cfg = |p: &str, m: &BTreeMap<String, String>| PresetConfig::from_profile(p, m).unwrap();
    let hash = |c: &PresetConfig| c.cache_key().split(':').nth(2).unwrap().to_string();
    let (a, r) = (cfg("B2B_ADMIN", &m), cfg("B2B_READER", &m));
    assert!(a.cache_key().starts_with("preset:B2B_ADMIN:"));
    assert!(r.cache_key().starts_with("preset:B2B_READER:"));
    // Same user, different passwords: the hashes differ, not only the
    // prefixes.
    let mut same_user = m.clone();
    same_user.insert("B2B_READER_OAUTH_USERNAME".into(), "svc-admin".into());
    assert_ne!(
        hash(&cfg("B2B_ADMIN", &same_user)),
        hash(&cfg("B2B_READER", &same_user))
    );
    // A child that sets nothing of its own resolves to the base's inputs
    // (the same token request); the prefix is hashed too, so the keys
    // still differ - one token per preset.
    let mut m2 = m.clone();
    m2.insert("B2B_OAUTH_USERNAME".into(), "svc-main".into());
    m2.insert("B2B_OAUTH_PASSWORD".into(), "pw-main".into());
    m2.insert("B2B_COPY_OAUTH_EXTENDS".into(), "B2B".into());
    let (base, copy) = (cfg("B2B", &m2), cfg("B2B_COPY", &m2));
    assert_eq!(copy.request(), base.request(), "identical resolved inputs");
    assert_ne!(copy.cache_key(), base.cache_key());
    assert_ne!(hash(&copy), hash(&base));
    // Debug and scrub of an inheriting preset stay secret-free.
    let d = format!("{a:?} {copy:?} {:?}", a.request());
    for s in ["pw-admin", "pw-main"] {
        assert!(!d.contains(s), "{s} in {d}");
    }
    assert_eq!(copy.scrub("echo pw-main"), format!("echo {MASK}"));
}

/// No preset input comes from the process environment.
#[test]
fn the_crate_never_reads_the_environment() {
    for src in [include_str!("lib.rs"), include_str!("tests.rs")] {
        let needle = ["env", "::var"].concat();
        assert!(!src.contains(&needle), "found a {needle} read");
    }
}

/// The measurement: discovering and resolving a preset against a 50-key
/// profile. `cargo test -p kludge-oauth --release probe_resolve --
/// --ignored --nocapture`.
#[test]
#[ignore]
fn probe_resolve_on_a_50_key_profile() {
    let mut m = pwd();
    m.insert("PWD_OAUTH_EXTRA".into(), "a=1,b={{OTHER_KEY_00}}".into());
    for i in 0..(50 - m.len()) {
        m.insert(format!("OTHER_KEY_{i:02}"), format!("value-{i}"));
    }
    assert_eq!(m.len(), 50);
    let n = 20_000;
    let t0 = std::time::Instant::now();
    for _ in 0..n {
        std::hint::black_box(discover(&m));
    }
    let disc = t0.elapsed() / n;
    let t0 = std::time::Instant::now();
    for _ in 0..n {
        std::hint::black_box(PresetConfig::from_profile("PWD", &m).unwrap());
    }
    let resolve = t0.elapsed() / n;
    let t0 = std::time::Instant::now();
    for _ in 0..n {
        let c = PresetConfig::from_profile("PWD", &m).unwrap();
        std::hint::black_box(c.cache_key());
    }
    let with_key = t0.elapsed() / n;
    // A service account two hops down a chain: the endpoint and client on
    // the root, the scope in the middle, the user on the leaf.
    let mut m = accounts();
    m.insert("B2B_ADMIN_RO_OAUTH_EXTENDS".into(), "B2B_ADMIN".into());
    m.insert("B2B_ADMIN_RO_OAUTH_PASSWORD".into(), "pw-ro".into());
    m.insert("B2B_OAUTH_EXTRA".into(), "u={{B2B_OAUTH_USERNAME}}".into());
    for i in 0..(50 - m.len()) {
        m.insert(format!("OTHER_KEY_{i:02}"), format!("value-{i}"));
    }
    assert_eq!(m.len(), 50);
    let t0 = std::time::Instant::now();
    for _ in 0..n {
        std::hint::black_box(discover(&m));
    }
    let chain_disc = t0.elapsed() / n;
    let t0 = std::time::Instant::now();
    for _ in 0..n {
        let c = PresetConfig::from_profile("B2B_ADMIN_RO", &m).unwrap();
        std::hint::black_box(c.cache_key());
    }
    let chain_key = t0.elapsed() / n;
    println!(
        "probe resolve (50 keys): discover {disc:?}, from_profile {resolve:?}, + cache_key {with_key:?}; \
         2-hop chain: discover {chain_disc:?}, from_profile + cache_key {chain_key:?}"
    );
    assert!(with_key < std::time::Duration::from_micros(50));
    assert!(chain_key < std::time::Duration::from_micros(50));
}
