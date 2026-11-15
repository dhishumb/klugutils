//! The account login: profile inputs exchanged for temporary IAM
//! credentials through a [`TokenExchange`]:
//! [`super::command::CommandExchange`] (`CLOUD_LOGIN_CMD`, the AWS
//! credential-process contract) or [`super::ping::PingSamlExchange`]
//! (`CLOUD_LOGIN_URL`, PingFederate + `AssumeRoleWithSAML`). The per-profile cache with expiry and
//! refresh-before-use is [`super::CredCache`].

use std::sync::Arc;

use super::command::CommandExchange;
use super::{AuthError, BoxFut, CloudEnv, CredentialSource, Creds, sigv4};

/// Turns a profile's inputs into temporary credentials (with their
/// expiry, `CredKind::Token`).
pub trait TokenExchange: Send + Sync {
    /// What the status row and `kludge cloud check` call it.
    fn name(&self) -> &'static str;
    /// What `kludge cloud check` prints for it (default: the name).
    fn label(&self) -> String {
        self.name().to_string()
    }
    /// The profile keys the result depends on (the cache key).
    fn inputs(&self) -> &'static [&'static str];
    /// What it runs, for the status row's `logging in (..)...`.
    fn origin(&self) -> &'static str {
        self.name()
    }
    /// Credentials for `env`, valid in `region` (may call out: runs on
    /// a worker).
    fn exchange<'a>(
        &'a self,
        env: &'a CloudEnv,
        region: &'a str,
    ) -> BoxFut<'a, Result<Creds, AuthError>>;
}

/// `AWS_REGION` plus whatever the [`TokenExchange`] reads.
pub struct AccountLogin {
    exchange: Arc<dyn TokenExchange>,
}

impl Default for AccountLogin {
    fn default() -> Self {
        Self::new()
    }
}

impl AccountLogin {
    /// The login through `CLOUD_LOGIN_CMD`.
    pub fn new() -> Self {
        Self::with_exchange(Arc::new(CommandExchange::new()))
    }

    /// The login over `exchange`.
    pub fn with_exchange(exchange: Arc<dyn TokenExchange>) -> Self {
        Self { exchange }
    }
}

impl CredentialSource for AccountLogin {
    fn name(&self) -> &'static str {
        self.exchange.name()
    }

    fn label(&self) -> String {
        self.exchange.label()
    }

    fn inputs(&self) -> &'static [&'static str] {
        self.exchange.inputs()
    }

    fn origin(&self) -> Option<&'static str> {
        Some(self.exchange.origin())
    }

    fn fingerprint(&self, env: &CloudEnv) -> String {
        // The exchange may read the exported env part too (a script's
        // own variables): an edit there logs in again.
        let mut text = env.fingerprint(self.inputs());
        for (k, v) in env.env_part() {
            text.push_str(&format!("\n{k}={v}"));
        }
        sigv4::sha256_hex(text.as_bytes())
    }

    fn credentials<'a>(&'a self, env: &'a CloudEnv) -> BoxFut<'a, Result<Creds, AuthError>> {
        Box::pin(async move {
            let Some(region) = env.region() else {
                return Err(AuthError::NotConfigured(
                    "set AWS_REGION in the profile".into(),
                ));
            };
            self.exchange.exchange(env, region).await
        })
    }
}
