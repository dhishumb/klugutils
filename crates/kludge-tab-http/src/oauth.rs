//! OAuth 2.0 tokens on send: refreshed on the worker before the request
//! when they are about to expire.
//!
//! A send whose auth is OAuth 2.0 checks the token first ([`needs_token`]:
//! no access token, or `expires_at - 30 s` has passed). Then, on the send
//! worker, before the request:
//!
//! - a refresh token -> the `refresh_token` grant (if that fails, a
//!   client-credentials / password config runs its own grant instead);
//! - no refresh token -> client credentials / password re-run their
//!   grant; a refresh-token config can't; authorization code still asks
//!   (`g` then `f`) and the request goes with the old token.
//!
//! One refresh is in flight per auth config ([`ensure_fresh`] holds a
//! per-config async lock, keyed by token URL, client, grant, scope and
//! user): a second send that arrives meanwhile waits and takes the token
//! the first one got. The new tokens come back with the response
//! (`SendMsg::Done::oauth`) and land on the auth they came from - the
//! request's, or the folder's / collection's it inherits.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, LazyLock, Mutex};

use crate::{OAuth2State, OAuthGrant, OAuthMsg, apply_vars, now_secs};

/// Tokens are refreshed this long before they expire.
pub(crate) const EARLY_SECS: i64 = 30;
/// A token with no expiry is reused from the in-flight cache this long.
const NO_EXPIRY_REUSE_SECS: i64 = 60;

/// A token a send fetched.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Refreshed {
    pub access_token: String,
    pub refresh_token: String,
    /// Unix seconds; 0 = the server gave no expiry.
    pub expires_at: i64,
    /// When it was fetched (Unix seconds).
    pub fetched_at: i64,
}

impl Refreshed {
    /// Put the tokens on `o`.
    pub(crate) fn apply(&self, o: &mut OAuth2State) {
        o.access_token = self.access_token.clone();
        if !self.refresh_token.is_empty() {
            o.refresh_token = self.refresh_token.clone();
        }
        o.expires_at = self.expires_at;
    }

    fn still_good(&self, now: i64) -> bool {
        if self.expires_at > 0 {
            self.expires_at - EARLY_SECS > now
        } else {
            now - self.fetched_at < NO_EXPIRY_REUSE_SECS
        }
    }
}

/// The token is missing or (about to be) expired.
pub(crate) fn needs_token(o: &OAuth2State, now: i64) -> bool {
    o.access_token.is_empty() || (o.expires_at > 0 && now >= o.expires_at - EARLY_SECS)
}

type Slot = Arc<tokio::sync::Mutex<Option<Refreshed>>>;

/// One lock (and the last token) per auth config, process-wide.
static IN_FLIGHT: LazyLock<Mutex<HashMap<String, Slot>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// The `grant_type=...` form for `grant` (`None`: it can't run unasked).
fn grant_form(
    o: &OAuth2State,
    vars: &BTreeMap<String, String>,
    grant: OAuthGrant,
) -> Result<Vec<(String, String)>, String> {
    let scope = apply_vars(&o.scope, vars);
    let mut form: Vec<(String, String)> = Vec::new();
    match grant {
        OAuthGrant::ClientCredentials => {
            form.push(("grant_type".into(), "client_credentials".into()));
        }
        OAuthGrant::Password => {
            let username = apply_vars(&o.username, vars);
            if username.is_empty() {
                return Err("the password grant needs a username".into());
            }
            form.push(("grant_type".into(), "password".into()));
            form.push(("username".into(), username));
            form.push(("password".into(), apply_vars(&o.password, vars)));
        }
        OAuthGrant::RefreshToken => {
            return Err("no refresh token: paste one in the Refresh token field".into());
        }
        OAuthGrant::AuthorizationCode => {
            return Err("no valid token: authorize again (g, then f)".into());
        }
    }
    if !scope.is_empty() {
        form.push(("scope".into(), scope));
    }
    Ok(form)
}

/// The `refresh_token` grant's form.
pub(crate) fn refresh_form(
    o: &OAuth2State,
    vars: &BTreeMap<String, String>,
) -> Vec<(String, String)> {
    let mut form = vec![
        ("grant_type".to_string(), "refresh_token".to_string()),
        (
            "refresh_token".to_string(),
            apply_vars(&o.refresh_token, vars),
        ),
    ];
    let scope = apply_vars(&o.scope, vars);
    if !scope.is_empty() {
        form.push(("scope".into(), scope));
    }
    form
}

async fn fetch(
    token_url: &str,
    mut form: Vec<(String, String)>,
    client_id: &str,
    client_secret: &str,
    old_refresh: &str,
) -> Result<Refreshed, String> {
    if !client_id.is_empty() {
        form.push(("client_id".into(), client_id.to_string()));
    }
    if !client_secret.is_empty() {
        form.push(("client_secret".into(), client_secret.to_string()));
    }
    match crate::perform_oauth_token_fetch(
        token_url.to_string(),
        form,
        client_id.to_string(),
        client_secret.to_string(),
    )
    .await
    {
        OAuthMsg::Done {
            access_token,
            refresh_token,
            expires_in,
        } => {
            let now = now_secs();
            Ok(Refreshed {
                access_token,
                refresh_token: if refresh_token.is_empty() {
                    old_refresh.to_string()
                } else {
                    refresh_token
                },
                expires_at: if expires_in > 0 { now + expires_in } else { 0 },
                fetched_at: now,
            })
        }
        OAuthMsg::Error(e) => Err(e),
    }
}

/// Make the token in `o` fresh: `Ok(None)` when it already is (or there
/// is nothing to fetch it with), `Ok(Some)` with the new tokens, `Err`
/// when a refresh was needed and failed (the send goes on with the old
/// token).
pub(crate) async fn ensure_fresh(
    o: &OAuth2State,
    vars: &BTreeMap<String, String>,
) -> Result<Option<Refreshed>, String> {
    let now = now_secs();
    if !needs_token(o, now) {
        return Ok(None);
    }
    let token_url = apply_vars(&o.token_url, vars);
    if token_url.is_empty() {
        return Ok(None);
    }
    let client_id = apply_vars(&o.client_id, vars);
    let client_secret = apply_vars(&o.client_secret, vars);
    let key = format!(
        "{token_url}\n{client_id}\n{:?}\n{}\n{}",
        o.grant,
        apply_vars(&o.scope, vars),
        apply_vars(&o.username, vars)
    );
    let slot = {
        let mut map = IN_FLIGHT.lock().unwrap_or_else(|e| e.into_inner());
        map.entry(key).or_default().clone()
    };
    let mut last = slot.lock().await;
    // Another send refreshed while this one waited: take its token.
    if let Some(r) = last.as_ref()
        && r.access_token != o.access_token
        && r.still_good(now_secs())
    {
        return Ok(Some(r.clone()));
    }
    let refresh = apply_vars(&o.refresh_token, vars);
    let got = if !refresh.is_empty() {
        match fetch(
            &token_url,
            refresh_form(o, vars),
            &client_id,
            &client_secret,
            &refresh,
        )
        .await
        {
            Ok(r) => Ok(r),
            Err(e) => match o.grant {
                OAuthGrant::ClientCredentials | OAuthGrant::Password => {
                    let form = grant_form(o, vars, o.grant)?;
                    fetch(&token_url, form, &client_id, &client_secret, "")
                        .await
                        .map_err(|e2| format!("refresh failed ({e}); {e2}"))
                }
                _ => Err(format!("refresh failed: {e}")),
            },
        }
    } else {
        let form = grant_form(o, vars, o.grant)?;
        fetch(&token_url, form, &client_id, &client_secret, "").await
    }?;
    *last = Some(got.clone());
    Ok(Some(got))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use crate::test_support::{net_rt, respond, serve};

    fn token_server(calls: Arc<AtomicUsize>, delay_ms: u64) -> String {
        serve(move |req, s| {
            if req.path.starts_with("/token") {
                let n = calls.fetch_add(1, Ordering::SeqCst) + 1;
                std::thread::sleep(std::time::Duration::from_millis(delay_ms));
                let body = format!(
                    r#"{{"access_token":"new-{n}","refresh_token":"r-{n}","expires_in":3600,"grant":"{}"}}"#,
                    if req.body.contains("grant_type=refresh_token") {
                        "refresh"
                    } else if req.body.contains("grant_type=client_credentials") {
                        "cc"
                    } else {
                        "other"
                    }
                );
                respond(s, 200, "application/json", &body);
            } else {
                respond(s, 404, "text/plain", "no");
            }
        })
    }

    fn expired(base: &str, grant: OAuthGrant, refresh: &str, client: &str) -> OAuth2State {
        OAuth2State {
            grant,
            token_url: format!("{base}/token"),
            client_id: client.into(),
            access_token: "old".into(),
            refresh_token: refresh.into(),
            expires_at: now_secs() - 5,
            ..OAuth2State::default()
        }
    }

    #[test]
    fn a_fresh_token_is_left_alone() {
        let o = OAuth2State {
            access_token: "t".into(),
            expires_at: now_secs() + 3600,
            ..OAuth2State::default()
        };
        assert!(!needs_token(&o, now_secs()));
        let soon = OAuth2State {
            expires_at: now_secs() + 10,
            ..o.clone()
        };
        assert!(needs_token(&soon, now_secs()), "inside the 30 s margin");
        let rt = net_rt();
        assert_eq!(rt.block_on(ensure_fresh(&o, &BTreeMap::new())), Ok(None));
    }

    /// Plan test 4: an expired token with a refresh token -> one refresh;
    /// two concurrent sends -> still one; client credentials with no
    /// refresh token re-run their grant; auth code asks.
    #[test]
    fn expired_tokens_refresh_once() {
        let rt = net_rt();
        let calls = Arc::new(AtomicUsize::new(0));
        let base = token_server(calls.clone(), 150);
        let vars = BTreeMap::new();

        let o = expired(&base, OAuthGrant::AuthorizationCode, "r-0", "concurrent");
        let (a, b) =
            rt.block_on(async { tokio::join!(ensure_fresh(&o, &vars), ensure_fresh(&o, &vars)) });
        let (a, b) = (a.unwrap().unwrap(), b.unwrap().unwrap());
        assert_eq!(calls.load(Ordering::SeqCst), 1, "one refresh for two sends");
        assert_eq!(a, b);
        assert_eq!(a.access_token, "new-1");
        assert_eq!(a.refresh_token, "r-1");
        assert!(a.expires_at > now_secs() + 3000);

        let cc = expired(&base, OAuthGrant::ClientCredentials, "", "cc");
        let r = rt.block_on(ensure_fresh(&cc, &vars)).unwrap().unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert_eq!(r.access_token, "new-2");

        let code = expired(&base, OAuthGrant::AuthorizationCode, "", "code");
        let e = rt.block_on(ensure_fresh(&code, &vars)).unwrap_err();
        assert!(e.contains("authorize again"), "{e}");
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }
}
