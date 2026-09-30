//! The account login: `CLOUD_USER` + `CLOUD_PASSWORD` (+ `AWS_REGION`)
//! exchanged for temporary IAM credentials.
//!
//! **A stub.** The exchange itself (endpoint, request / response shape,
//! token lifetime, refresh) is not specified yet, so the default
//! [`TokenExchange`] answers `NotConfigured("account login flow not
//! specified yet")`. Everything around it is real: the input checks
//! here, and the per-profile cache with expiry and refresh-before-use in
//! [`super::CredCache`] (tested against a fake exchange).

use std::sync::Arc;

use super::{AuthError, BoxFut, CloudEnv, CredentialSource, Creds};

/// The one piece left to specify: turn the account pair into temporary
/// credentials (with their expiry, `CredKind::Token`).
pub trait TokenExchange: Send + Sync {
    /// Exchange `user` / `password` for credentials valid in `region`.
    fn exchange<'a>(
        &'a self,
        user: &'a str,
        password: &'a str,
        region: &'a str,
    ) -> BoxFut<'a, Result<Creds, AuthError>>;
}

/// The placeholder exchange.
pub struct Unspecified;

/// What the placeholder says (and the status row shows).
pub const NOT_SPECIFIED: &str = "account login flow not specified yet";

impl TokenExchange for Unspecified {
    fn exchange<'a>(
        &'a self,
        _user: &'a str,
        _password: &'a str,
        _region: &'a str,
    ) -> BoxFut<'a, Result<Creds, AuthError>> {
        Box::pin(async { Err(AuthError::NotConfigured(NOT_SPECIFIED.into())) })
    }
}

/// `CLOUD_USER` / `CLOUD_PASSWORD` / `AWS_REGION` through a
/// [`TokenExchange`].
pub struct AccountLogin {
    exchange: Arc<dyn TokenExchange>,
}

impl Default for AccountLogin {
    fn default() -> Self {
        Self::new()
    }
}

impl AccountLogin {
    /// The login with the (unspecified) default exchange.
    pub fn new() -> Self {
        Self::with_exchange(Arc::new(Unspecified))
    }

    /// The login over `exchange` (tests; the real flow once specified).
    pub fn with_exchange(exchange: Arc<dyn TokenExchange>) -> Self {
        Self { exchange }
    }
}

const INPUTS: &[&str] = &[
    "CLOUD_USER",
    "CLOUD_PASSWORD",
    "AWS_REGION",
    "AWS_DEFAULT_REGION",
];

impl CredentialSource for AccountLogin {
    fn name(&self) -> &'static str {
        "account login"
    }

    fn inputs(&self) -> &'static [&'static str] {
        INPUTS
    }

    fn credentials<'a>(&'a self, env: &'a CloudEnv) -> BoxFut<'a, Result<Creds, AuthError>> {
        Box::pin(async move {
            let mut missing = env.missing(&["CLOUD_USER", "CLOUD_PASSWORD"]);
            if env.region().is_none() {
                missing.push("AWS_REGION");
            }
            if !missing.is_empty() {
                return Err(AuthError::NotConfigured(format!(
                    "set {} in the profile",
                    missing.join(", ")
                )));
            }
            let (user, pw) = (
                env.get("CLOUD_USER").unwrap_or_default(),
                env.get("CLOUD_PASSWORD").unwrap_or_default(),
            );
            let region = env.region().unwrap_or_default();
            self.exchange.exchange(user, pw, region).await
        })
    }
}
