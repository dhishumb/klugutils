//! Plan `cloud-vault-view.md` tests 1 and 2: the login request (SigV4
//! over `GetCallerIdentity` against a vector computed independently -
//! Python's `hashlib` / `hmac` over the same inputs, the AWS suite's
//! credentials and time -, the server-id header signed, the body's
//! base64 fields, the role derivation) and the client against the fake
//! Vault on loopback (login, `LIST`, `GET data` / `metadata` /
//! `?version=N`, `renew-self`, the token and namespace headers, Vault's
//! `errors` verbatim, the lease: renewed, or a new login).

use super::*;
use crate::auth::CredKind;
use crate::mock::{VAULT_ROLE, VAULT_ROLE_ARN, VAULT_SECRET, VaultState, vault_env, vault_fake};

const SECRET: &str = "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY";

fn creds(token: Option<&str>) -> Creds {
    Creds {
        access_key_id: "AKIDEXAMPLE".into(),
        secret_access_key: SECRET.into(),
        session_token: token.map(str::to_string),
        region: "us-east-1".into(),
        expires_at: None,
        kind: CredKind::Static,
        stored: false,
    }
}

fn env(pairs: &[(&str, &str)]) -> CloudEnv {
    CloudEnv::new(
        "p",
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect(),
        vec![],
    )
}

fn cfg(pairs: &[(&str, &str)]) -> VaultConfig {
    VaultConfig::from_env(&env(pairs)).unwrap().unwrap()
}

fn t() -> AmzTime {
    AmzTime::parse("20150830T123600Z").unwrap()
}

fn unb64(s: &Value) -> String {
    String::from_utf8(
        base64::engine::general_purpose::STANDARD
            .decode(s.as_str().unwrap())
            .unwrap(),
    )
    .unwrap()
}

/// Plan test 1: the signed `GetCallerIdentity` and the login body.
#[test]
fn the_login_request_is_signed_and_encoded() {
    // No session token, no server id: the vector.
    let c = cfg(&[("VAULT_ADDRESS", "https://vault.example:8200/")]);
    assert_eq!(c.address, "https://vault.example:8200");
    let r = login_request(&c, "111111111111_reader", &creds(None), &t());
    assert_eq!(
        r.signed.canonical_request,
        "POST\n/\n\ncontent-type:application/x-www-form-urlencoded; charset=utf-8\n\
         host:sts.us-east-1.amazonaws.com\nx-amz-date:20150830T123600Z\n\n\
         content-type;host;x-amz-date\n\
         ab821ae955788b0e33ebd34c208442ccfc2d406e2edc5e7a39bd6458fbb4f843"
    );
    assert_eq!(
        r.signed.string_to_sign,
        "AWS4-HMAC-SHA256\n20150830T123600Z\n20150830/us-east-1/sts/aws4_request\n\
         74f85d64795bc5f30af8b92378344f5c25c0d305498fca44ea38f6a5a1d5860f"
    );
    assert_eq!(
        r.signed.signature,
        "52a8540fea00e731072179f763577cbe2a45eac2c5d32fb4d785f3eefac88165"
    );
    assert_eq!(r.path, "auth/aws/login");
    let b = &r.body;
    assert_eq!(b["role"], "111111111111_reader");
    assert_eq!(b["iam_http_request_method"], "POST");
    assert_eq!(
        unb64(&b["iam_request_url"]),
        "https://sts.us-east-1.amazonaws.com/"
    );
    assert_eq!(unb64(&b["iam_request_body"]), STS_BODY);
    let h: Value = serde_json::from_str(&unb64(&b["iam_request_headers"])).unwrap();
    assert_eq!(h["Content-Type"], json!([STS_CONTENT_TYPE]));
    assert_eq!(h["X-Amz-Date"], json!(["20150830T123600Z"]));
    assert_eq!(
        h["Authorization"],
        json!([
            "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20150830/us-east-1/sts/aws4_request, \
             SignedHeaders=content-type;host;x-amz-date, \
             Signature=52a8540fea00e731072179f763577cbe2a45eac2c5d32fb4d785f3eefac88165"
        ])
    );
    assert!(h.get("X-Amz-Security-Token").is_none());
    assert!(h.get(SERVER_ID_HEADER).is_none());

    // A session token and the server id: both signed, both replayed.
    let c = cfg(&[
        ("VAULT_ADDRESS", "https://vault.example:8200/v1"),
        ("VAULT_IAM_SERVER_ID", "vault.example"),
    ]);
    assert_eq!(c.address, "https://vault.example:8200");
    let r = login_request(&c, "r", &creds(Some("SESSIONTOKEN")), &t());
    assert!(
        r.signed.canonical_request.contains(
            "x-amz-security-token:SESSIONTOKEN\nx-vault-aws-iam-server-id:vault.example\n\n\
             content-type;host;x-amz-date;x-amz-security-token;x-vault-aws-iam-server-id\n"
        ),
        "{}",
        r.signed.canonical_request
    );
    assert_eq!(
        r.signed.string_to_sign,
        "AWS4-HMAC-SHA256\n20150830T123600Z\n20150830/us-east-1/sts/aws4_request\n\
         4b5f90dc193671f9c4485a4224156e8a65c2d37e7e4ff1d69874fd4a9ed398ec"
    );
    assert_eq!(
        r.signed.signature,
        "ddc84167b88969011b82ad9ce44c6505d348d3ee46ef112729458ab5b5461ebc"
    );
    let h: Value = serde_json::from_str(&unb64(&r.body["iam_request_headers"])).unwrap();
    assert_eq!(h[SERVER_ID_HEADER], json!(["vault.example"]));
    assert_eq!(h["X-Amz-Security-Token"], json!(["SESSIONTOKEN"]));
    assert!(h["Authorization"][0].as_str().unwrap().contains(
        "SignedHeaders=content-type;host;x-amz-date;x-amz-security-token;x-vault-aws-iam-server-id,"
    ));

    // The STS region: AWS_STS_REGION, else AWS_REGION; `global`.
    let c = cfg(&[
        ("VAULT_ADDRESS", "http://127.0.0.1:1"),
        ("AWS_REGION", "eu-west-1"),
    ]);
    let r = login_request(&c, "r", &creds(None), &t());
    assert_eq!(r.sts_url, "https://sts.eu-west-1.amazonaws.com/");
    assert!(r.signed.string_to_sign.contains("/eu-west-1/sts/"));
    let c = cfg(&[
        ("VAULT_ADDRESS", "http://127.0.0.1:1"),
        ("AWS_REGION", "eu-west-1"),
        ("AWS_STS_REGION", "global"),
    ]);
    let r = login_request(&c, "r", &creds(None), &t());
    assert_eq!(r.sts_url, "https://sts.amazonaws.com/");
    assert!(r.signed.string_to_sign.contains("/us-east-1/sts/"));
    assert!(
        r.signed
            .canonical_request
            .contains("host:sts.amazonaws.com\n")
    );
    assert_eq!(
        sts_url("cn-north-1"),
        "https://sts.cn-north-1.amazonaws.com.cn/"
    );
}

/// Plan test 1: the role from an ARN, from account + name, `VAULT_ROLE`.
#[test]
fn the_role_is_derived() {
    assert_eq!(
        role_from_arn("arn:aws:iam::123456789012:role/reader").as_deref(),
        Some("123456789012_reader")
    );
    assert_eq!(
        role_from_arn("arn:aws:iam::123456789012:role/team/sub/reader").as_deref(),
        Some("123456789012_reader")
    );
    assert_eq!(
        role_from_arn("arn:aws:sts::123456789012:assumed-role/reader/me@example.com").as_deref(),
        Some("123456789012_reader")
    );
    assert_eq!(role_from_arn("arn:aws:iam::123456789012:user/me"), None);
    assert_eq!(role_from_arn("reader"), None);
    let role = |p: &[(&str, &str)]| derive_role(&env(p));
    assert_eq!(
        role(&[("CLOUD_ROLE", VAULT_ROLE_ARN)]).as_deref(),
        Ok(VAULT_ROLE)
    );
    assert_eq!(
        role(&[
            ("CLOUD_ROLE", "reader"),
            ("CLOUD_ACCOUNT", "1111-1111-1111")
        ])
        .as_deref(),
        Ok(VAULT_ROLE)
    );
    assert_eq!(
        role(&[("CLOUD_ROLE", VAULT_ROLE_ARN), ("VAULT_ROLE", "custom")]).as_deref(),
        Ok("custom")
    );
    let e = role(&[("CLOUD_ROLE", "reader")]).unwrap_err();
    assert!(
        e.contains("CLOUD_ACCOUNT") && e.contains("VAULT_ROLE"),
        "{e}"
    );
    let e = role(&[]).unwrap_err();
    assert!(e.contains("VAULT_ROLE") && e.contains("CLOUD_ROLE"), "{e}");
    let e = role(&[("CLOUD_ROLE", "arn:aws:iam::1:user/x")]).unwrap_err();
    assert!(e.contains("not a role ARN"), "{e}");
}

/// The config: unset, defaults, overrides, a bad address.
#[test]
fn the_config_comes_from_the_profile() {
    assert!(VaultConfig::from_env(&env(&[])).is_none());
    let e = VaultConfig::from_env(&env(&[("VAULT_ADDRESS", "vault.example")]))
        .unwrap()
        .unwrap_err();
    assert!(e.starts_with("VAULT_ADDRESS: "), "{e}");
    let c = cfg(&[("VAULT_ADDRESS", "https://v.example")]);
    assert_eq!(
        (c.mount.as_str(), c.kv.as_str()),
        (DEFAULT_MOUNT, DEFAULT_KV)
    );
    assert_eq!(c.sts_region, "us-east-1");
    assert!(c.role.is_err());
    let c = cfg(&[
        ("VAULT_ADDRESS", "https://v.example"),
        ("VAULT_MOUNT", "/aws-dev/"),
        ("VAULT_KV_MOUNT", "secret"),
        ("VAULT_NAMESPACE", "team"),
        ("VAULT_ROLE", "r"),
    ]);
    assert_eq!(
        (c.mount.as_str(), c.kv.as_str(), c.namespace.as_deref()),
        ("aws-dev", "secret", Some("team"))
    );
    assert_eq!(c.role.as_deref(), Ok("r"));
    // Every key the view reads is a profile key (a change resets it).
    for k in PROFILE_KEYS {
        assert!(crate::auth::PROFILE_KEYS.contains(k), "{k}");
    }
}

fn rt() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

fn access(env: CloudEnv) -> Access {
    Access {
        env,
        creds: Some(creds(Some("SESSIONTOKEN"))),
    }
}

/// Plan test 2: every read against the fake, with the token; the
/// namespace header; Vault's errors verbatim.
#[test]
fn reads_against_a_fake_vault() {
    let f = vault_fake(VaultState::sample());
    let hub = VaultHub::default();
    let mut e = vault_env("dev", &f.address).env_part().to_vec();
    e.push(("VAULT_NAMESPACE".into(), "team-a".into()));
    let env = CloudEnv::new("dev", e, vec![]);
    let c = VaultConfig::from_env(&env).unwrap().unwrap();
    let a = access(env);
    rt().block_on(async {
        let top = hub.list(&c, &a, "").await.unwrap();
        assert_eq!(top, vec!["ap000001/", "ap000002/"]);
        assert_eq!(hub.logins(), 1);
        let app = hub.list(&c, &a, "ap000001/").await.unwrap();
        assert_eq!(app, vec!["plat/"]);
        let t1 = hub.list(&c, &a, "ap000001/plat/tenant01/").await.unwrap();
        assert_eq!(t1, vec!["db", "userName"]);
        // No such folder: empty, not an error (Vault answers 404).
        assert!(hub.list(&c, &a, "ap000001/nope/").await.unwrap().is_empty());
        let s = hub
            .read(&c, &a, "ap000001/plat/tenant01/userName", None)
            .await
            .unwrap();
        assert_eq!(s.version, Some(3));
        assert_eq!(
            s.pairs,
            vec![
                ("password".to_string(), VAULT_SECRET.to_string()),
                ("port".to_string(), "5432".to_string()),
                ("userName".to_string(), "svc-user".to_string()),
            ]
        );
        assert!(s.created.as_deref().unwrap().starts_with("2026-01-03"));
        // `Debug` names keys, never a value.
        let dbg = format!("{s:?}");
        assert!(
            dbg.contains("password") && !dbg.contains(VAULT_SECRET),
            "{dbg}"
        );
        let old = hub
            .read(&c, &a, "ap000001/plat/tenant01/userName", Some(1))
            .await
            .unwrap();
        assert_eq!(old.version, Some(1));
        assert_eq!(old.pairs, vec![("userName".into(), "svc-old".into())]);
        let gone = hub
            .read(&c, &a, "ap000001/plat/tenant01/userName", Some(2))
            .await
            .unwrap();
        assert!(gone.pairs.is_empty() && gone.deleted.is_some(), "{gone:?}");
        let m = hub
            .metadata(&c, &a, "ap000001/plat/tenant01/userName")
            .await
            .unwrap();
        assert_eq!(versions_of(&m), (Some(3), vec![1, 2, 3]));
        assert_eq!(m["custom_metadata"]["owner"], "team-a");
    });
    let log = f.log.lock().unwrap().clone();
    let lines: Vec<String> = log.iter().map(|r| r.line()).collect();
    assert_eq!(
        lines,
        vec![
            "POST /v1/auth/aws/login",
            "GET /v1/kv2/metadata/?list=true",
            "GET /v1/kv2/metadata/ap000001/?list=true",
            "GET /v1/kv2/metadata/ap000001/plat/tenant01/?list=true",
            "GET /v1/kv2/metadata/ap000001/nope/?list=true",
            "GET /v1/kv2/data/ap000001/plat/tenant01/userName",
            "GET /v1/kv2/data/ap000001/plat/tenant01/userName?version=1",
            "GET /v1/kv2/data/ap000001/plat/tenant01/userName?version=2",
            "GET /v1/kv2/metadata/ap000001/plat/tenant01/userName",
        ]
    );
    // The login carries no token; every read carries the one it got;
    // all of them the namespace.
    assert!(log[0].token.is_none());
    assert!(
        log[1..]
            .iter()
            .all(|r| r.token.as_deref() == Some("hvs.fake-1"))
    );
    assert!(log.iter().all(|r| r.namespace.as_deref() == Some("team-a")));
    // The login body: the role, and the signed request with its token.
    let body: Value = serde_json::from_str(&log[0].body).unwrap();
    assert_eq!(body["role"], VAULT_ROLE);
    let h: Value = serde_json::from_str(&unb64(&body["iam_request_headers"])).unwrap();
    assert_eq!(h["X-Amz-Security-Token"], json!(["SESSIONTOKEN"]));
}

/// Plan test 2: a 403 and a refused login say Vault's `errors`, the
/// status, the request and the role - and never the token or a key.
#[test]
fn vault_errors_surface_verbatim() {
    let mut st = VaultState::sample();
    st.forbidden = vec!["ap000002/".into()];
    st.top_forbidden = true;
    st.server_id = Some("vault.example".into());
    let f = vault_fake(st);
    let hub = VaultHub::default();
    let env = vault_env("dev", &f.address);
    let c = VaultConfig::from_env(&env).unwrap().unwrap();
    let a = access(env.clone());
    rt().block_on(async {
        // The mount wants the server-id header.
        let e = hub.list(&c, &a, "ap000001/").await.unwrap_err();
        assert_eq!(e.status, Some(400));
        assert_eq!(
            e.text,
            "vault login 400 (auth/aws, role 111111111111_reader): missing header \
             \"X-Vault-AWS-IAM-Server-ID\""
        );
        // With it: in. The top level is refused, ap000002 too.
        let mut e2 = env.env_part().to_vec();
        e2.push(("VAULT_IAM_SERVER_ID".into(), "vault.example".into()));
        let env2 = CloudEnv::new("dev", e2, vec![]);
        let c2 = VaultConfig::from_env(&env2).unwrap().unwrap();
        let a2 = access(env2.clone());
        let e = hub.list(&c2, &a2, "").await.unwrap_err();
        assert!(e.forbidden());
        assert_eq!(
            e.text,
            "vault 403 LIST kv2/metadata/: permission denied (role 111111111111_reader)"
        );
        let e = hub
            .read(&c2, &a2, "ap000002/plat/svc/token", None)
            .await
            .unwrap_err();
        assert_eq!(
            e.text,
            "vault 403 GET kv2/data/ap000002/plat/svc/token: permission denied (role \
             111111111111_reader)"
        );
        assert_eq!(
            hub.list(&c2, &a2, "ap000001/").await.unwrap(),
            vec!["plat/"]
        );
        // A role the mount does not know.
        let mut e3 = env2.env_part().to_vec();
        e3.push(("VAULT_ROLE".into(), "nobody".into()));
        let env3 = CloudEnv::new("dev", e3, vec![]);
        let c3 = VaultConfig::from_env(&env3).unwrap().unwrap();
        let e = hub.list(&c3, &access(env3), "").await.unwrap_err();
        assert_eq!(
            e.text,
            "vault login 400 (auth/aws, role nobody): entry for role nobody not found"
        );
        let t = &e.text;
        assert!(!t.contains("hvs.") && !t.contains(SECRET) && !t.contains("SESSIONTOKEN"));
        // No credentials: said before anything is sent.
        let n = f.lines().len();
        let none = Access {
            env: env2.clone(),
            creds: None,
        };
        let hub2 = VaultHub::default();
        let e = hub2.list(&c2, &none, "").await.unwrap_err();
        assert_eq!(e.text, "no credentials for this call");
        assert_eq!(f.lines().len(), n);
    });
}

/// Plan test 2: the lease - inside it the token is reused, near its end
/// a renewable one is renewed (`renew-self`), a non-renewable one (or a
/// failed renewal) logs in again; `fresh` always logs in.
#[test]
fn the_lease_renews_or_logs_in_again() {
    let now = Arc::new(Mutex::new(SystemTime::now()));
    let n2 = now.clone();
    let clock: Clock = Arc::new(move || *n2.lock().unwrap());
    let advance = |s: u64| {
        let mut n = now.lock().unwrap();
        *n += Duration::from_secs(s);
    };
    let f = vault_fake(VaultState::sample());
    let hub = VaultHub::with_clock(clock.clone());
    let env = vault_env("dev", &f.address);
    let c = VaultConfig::from_env(&env).unwrap().unwrap();
    let a = access(env);
    let r = rt();
    let list = |h: &VaultHub| r.block_on(h.list(&c, &a, "ap000001/")).unwrap();
    list(&hub);
    list(&hub);
    assert_eq!((hub.logins(), hub.renewals()), (1, 0), "{:?}", f.lines());
    let t = r.block_on(hub.token(&c, &a, false)).unwrap();
    assert_eq!(lease_text(t.left(hub.now())), "60m");
    // Into the last minute of the lease: renewed, the same token.
    advance(3541);
    list(&hub);
    assert_eq!((hub.logins(), hub.renewals()), (1, 1));
    assert_eq!(f.count("POST /v1/auth/token/renew-self"), 1);
    assert_eq!(
        f.log.lock().unwrap().last().unwrap().token.as_deref(),
        Some("hvs.fake-1")
    );
    // Past the lease entirely: no renewal, a new login.
    advance(4000);
    list(&hub);
    assert_eq!((hub.logins(), hub.renewals()), (2, 1));
    // A non-renewable token near its end: a new login.
    f.state.lock().unwrap().renewable = false;
    let hub = VaultHub::with_clock(clock);
    list(&hub);
    advance(3541);
    list(&hub);
    assert_eq!((hub.logins(), hub.renewals()), (2, 0));
    // `fresh`: a login whatever is held.
    r.block_on(hub.token(&c, &a, true)).unwrap();
    assert_eq!(hub.logins(), 3);
    assert_eq!(hub.held(), 1);
    // Nothing was written anywhere: the hub is memory only (no store).
    let dbg = format!("{t:?}");
    assert!(!dbg.contains("hvs."), "{dbg}");
}

/// The memory rule: the sweep drops a token whose lease ran out and a
/// no-expiry one a day old, keeps a live one; a read after logs in
/// again (the fake Vault).
#[test]
fn the_sweep_drops_expired_and_day_old_tokens() {
    let now = Arc::new(Mutex::new(SystemTime::now()));
    let n2 = now.clone();
    let clock: Clock = Arc::new(move || *n2.lock().unwrap());
    let advance = |s: u64| {
        let mut n = now.lock().unwrap();
        *n += Duration::from_secs(s);
    };
    let f = vault_fake(VaultState::sample());
    let hub = VaultHub::with_clock(clock.clone());
    let env = vault_env("dev", &f.address);
    let c = VaultConfig::from_env(&env).unwrap().unwrap();
    let a = access(env);
    let r = rt();
    r.block_on(hub.list(&c, &a, "ap000001/")).unwrap();
    assert_eq!(hub.held(), 1);
    assert_eq!(hub.sweep_expired(), 0, "the lease is live");
    let t = Token {
        secret: "no-expiry".into(),
        lease: Duration::ZERO,
        renewable: false,
        obtained: hub.now(),
    };
    r.block_on(hub.tokens.lock()).insert("other".into(), t);
    // Past the 60 m lease: the leased token goes, the no-expiry one stays.
    advance(3601);
    assert_eq!(hub.sweep_expired(), 1);
    assert_eq!(hub.held(), 1);
    // A day old: the no-expiry one goes too.
    advance(24 * 3600);
    assert_eq!(hub.sweep_expired(), 1);
    assert_eq!(hub.held(), 0);
    // A read logs in again.
    r.block_on(hub.list(&c, &a, "ap000001/")).unwrap();
    assert_eq!(hub.logins(), 2);
}
