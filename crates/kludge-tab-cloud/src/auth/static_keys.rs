//! Static keys straight from the profile.

use super::{AuthError, BoxFut, CloudEnv, CredKind, CredentialSource, Creds};

/// `AWS_ACCESS_KEY_ID` / `AWS_SECRET_ACCESS_KEY` / `AWS_SESSION_TOKEN`
/// (optional) / `AWS_REGION` from the profile's env part (its http part
/// as the fallback). They never expire as far as the cache knows.
pub struct StaticKeys;

const INPUTS: &[&str] = &[
    "AWS_ACCESS_KEY_ID",
    "AWS_SECRET_ACCESS_KEY",
    "AWS_SESSION_TOKEN",
    "AWS_REGION",
    "AWS_DEFAULT_REGION",
];

impl CredentialSource for StaticKeys {
    fn name(&self) -> &'static str {
        "static"
    }

    fn inputs(&self) -> &'static [&'static str] {
        INPUTS
    }

    fn credentials<'a>(&'a self, env: &'a CloudEnv) -> BoxFut<'a, Result<Creds, AuthError>> {
        Box::pin(async move {
            let mut missing = env.missing(&["AWS_ACCESS_KEY_ID", "AWS_SECRET_ACCESS_KEY"]);
            if env.region().is_none() {
                missing.push("AWS_REGION");
            }
            if !missing.is_empty() {
                let why = super::not_configured_reason(env);
                return Err(AuthError::NotConfigured(if why.is_empty() {
                    format!("set {} in the profile", missing.join(", "))
                } else {
                    why
                }));
            }
            let get = |k| env.get(k).unwrap_or_default().to_string();
            Ok(Creds {
                access_key_id: get("AWS_ACCESS_KEY_ID"),
                secret_access_key: get("AWS_SECRET_ACCESS_KEY"),
                session_token: env.get("AWS_SESSION_TOKEN").map(str::to_string),
                region: env.region().unwrap_or_default().to_string(),
                expires_at: None,
                kind: CredKind::Static,
                stored: false,
            })
        })
    }
}
