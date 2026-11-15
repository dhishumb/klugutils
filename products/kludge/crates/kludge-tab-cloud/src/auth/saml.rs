//! The SAML half of the Ping login: decode the assertion Ping posted,
//! read the AWS roles it offers (`.../SAML/Attributes/Role`, each
//! `role-arn,principal-arn` in either order) and its
//! `.../SAML/Attributes/SessionDuration`, pick the profile's role
//! (`CLOUD_ROLE` = a role name or ARN, `CLOUD_ACCOUNT` = the 12-digit
//! account) and exchange it at STS: `AssumeRoleWithSAML`, form-encoded,
//! **unsigned** (the assertion is the authentication), answered in XML.
//! Errors name what is wrong, never the assertion or a key.

use std::time::SystemTime;

use base64::Engine;

/// The attribute that lists the roles.
pub const ROLE_ATTR: &str = "https://aws.amazon.com/SAML/Attributes/Role";
/// The attribute that bounds the session, in seconds.
pub const DURATION_ATTR: &str = "https://aws.amazon.com/SAML/Attributes/SessionDuration";
/// The session length asked for when nothing says otherwise.
pub const DEFAULT_DURATION: u64 = 3600;
/// STS's bounds for `DurationSeconds`.
pub const MIN_DURATION: u64 = 900;
pub const MAX_DURATION: u64 = 43_200;

/// One role the assertion offers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SamlRole {
    pub role_arn: String,
    pub principal_arn: String,
    /// The role ARN's account.
    pub account: String,
    /// The role's name (the last segment after `role/`).
    pub name: String,
}

impl SamlRole {
    /// `account/name`, as errors list it.
    pub fn short(&self) -> String {
        format!("{}/{}", self.account, self.name)
    }

    /// From one attribute value (`arn,arn` in either order).
    fn parse(value: &str) -> Option<Self> {
        let parts: Vec<&str> = value.split(',').map(str::trim).collect();
        if parts.len() != 2 {
            return None;
        }
        let role = parts.iter().find(|p| p.contains(":role/"))?;
        let principal = parts.iter().find(|p| p.contains(":saml-provider/"))?;
        let account = role.split(':').nth(4).unwrap_or("").to_string();
        let name = role.rsplit('/').next().unwrap_or("").to_string();
        Some(Self {
            role_arn: role.to_string(),
            principal_arn: principal.to_string(),
            account,
            name,
        })
    }
}

/// What the assertion says that matters here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Assertion {
    pub roles: Vec<SamlRole>,
    pub session_duration: Option<u64>,
}

/// The base64 `SAMLResponse` as XML text (whitespace in it ignored).
pub fn decode_assertion(b64: &str) -> Result<String, String> {
    let clean: String = b64.split_whitespace().collect();
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(clean.as_bytes())
        .map_err(|_| "the SAMLResponse Ping sent is not base64".to_string())?;
    String::from_utf8(bytes).map_err(|_| "the SAMLResponse Ping sent is not UTF-8 XML".to_string())
}

/// The roles and session duration of a SAML response.
pub fn parse_assertion(xml: &str) -> Result<Assertion, String> {
    let doc = roxmltree::Document::parse(xml)
        .map_err(|e| format!("the SAMLResponse Ping sent is not XML ({e})"))?;
    let mut roles: Vec<SamlRole> = Vec::new();
    let mut bad = 0usize;
    let mut session_duration = None;
    let mut encrypted = false;
    for n in doc.descendants().filter(|n| n.is_element()) {
        let tag = n.tag_name().name();
        if tag == "EncryptedAssertion" {
            encrypted = true;
        }
        if tag != "Attribute" {
            continue;
        }
        let values = n
            .children()
            .filter(|c| c.is_element() && c.tag_name().name() == "AttributeValue")
            .map(|c| c.text().unwrap_or("").trim().to_string());
        match n.attribute("Name") {
            Some(ROLE_ATTR) => {
                for v in values {
                    match SamlRole::parse(&v) {
                        Some(r) if !roles.contains(&r) => roles.push(r),
                        Some(_) => {}
                        None => bad += 1,
                    }
                }
            }
            Some(DURATION_ATTR) => {
                session_duration = values.into_iter().find_map(|v| v.parse::<u64>().ok());
            }
            _ => {}
        }
    }
    if roles.is_empty() {
        return Err(if encrypted {
            "the SAML assertion is encrypted: kludge can't read its roles (ask for an \
             unencrypted assertion for AWS)"
                .into()
        } else if bad > 0 {
            format!("the SAML assertion's {bad} role value(s) are not `role-arn,provider-arn`")
        } else {
            format!("the SAML assertion offers no AWS role (no {ROLE_ATTR} attribute)")
        });
    }
    Ok(Assertion {
        roles,
        session_duration,
    })
}

/// The role `CLOUD_ROLE` (`role`: a name or a full ARN) and
/// `CLOUD_ACCOUNT` (`account`) pick: every one that is set must match;
/// with neither set the only role offered. Errors list the offered
/// `account/name` pairs.
pub fn pick_role<'r>(
    roles: &'r [SamlRole],
    role: Option<&str>,
    account: Option<&str>,
) -> Result<&'r SamlRole, String> {
    let account = account.map(|a| a.replace(['-', ' '], ""));
    let matches_role = |r: &SamlRole| match role {
        None => true,
        Some(want) if want.starts_with("arn:") => r.role_arn.eq_ignore_ascii_case(want),
        Some(want) => {
            let path_name = r.role_arn.split_once(":role/").map_or("", |(_, p)| p);
            r.name.eq_ignore_ascii_case(want) || path_name.eq_ignore_ascii_case(want)
        }
    };
    let matches_account = |r: &SamlRole| account.as_deref().is_none_or(|a| r.account == a);
    let hits: Vec<&SamlRole> = roles
        .iter()
        .filter(|r| matches_role(r) && matches_account(r))
        .collect();
    let offered = || {
        roles
            .iter()
            .map(SamlRole::short)
            .collect::<Vec<_>>()
            .join(", ")
    };
    match (hits.len(), role.is_some() || account.is_some()) {
        (1, _) => Ok(hits[0]),
        (0, _) => {
            let keys = match (role.is_some(), account.is_some()) {
                (true, true) => "CLOUD_ROLE and CLOUD_ACCOUNT",
                (true, false) => "CLOUD_ROLE",
                _ => "CLOUD_ACCOUNT",
            };
            Err(format!(
                "no role in the SAML assertion matches {keys}; offered: {}",
                offered()
            ))
        }
        (n, false) => Err(format!(
            "the SAML assertion offers {n} roles: set CLOUD_ROLE (a role name or ARN) and/or \
             CLOUD_ACCOUNT to pick one: {}",
            offered()
        )),
        (n, true) => Err(format!(
            "{n} roles in the SAML assertion match: set CLOUD_ROLE (a role name or ARN) and \
             CLOUD_ACCOUNT to pick one: {}",
            hits.iter()
                .map(|r| r.short())
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

/// `DurationSeconds`: `CLOUD_TOKEN_TTL_MIN` (as seconds, `ttl`) when
/// set, else the assertion's `SessionDuration`, else an hour; held to
/// STS's 900..=43200.
pub fn duration_seconds(ttl: Option<u64>, session: Option<u64>) -> u64 {
    ttl.or(session)
        .unwrap_or(DEFAULT_DURATION)
        .clamp(MIN_DURATION, MAX_DURATION)
}

/// The `AssumeRoleWithSAML` form body.
pub fn sts_body(role: &SamlRole, assertion: &str, duration: u64) -> String {
    super::ping::form_encode(&[
        ("Action".into(), "AssumeRoleWithSAML".into()),
        ("Version".into(), "2011-06-15".into()),
        ("RoleArn".into(), role.role_arn.clone()),
        ("PrincipalArn".into(), role.principal_arn.clone()),
        ("SAMLAssertion".into(), assertion.to_string()),
        ("DurationSeconds".into(), duration.to_string()),
    ])
}

/// The temporary keys STS answered with.
#[derive(Clone)]
pub struct StsCreds {
    pub access_key_id: String,
    pub secret_access_key: String,
    pub session_token: String,
    pub expiration: SystemTime,
}

impl std::fmt::Debug for StsCreds {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StsCreds")
            .field("expiration", &self.expiration)
            .finish_non_exhaustive()
    }
}

/// Parse an STS answer: the credentials of an
/// `AssumeRoleWithSAMLResponse`, or an `<Error>`'s `Code: Message`.
/// `status` names a body that is neither.
pub fn parse_sts(status: u16, xml: &str) -> Result<StsCreds, String> {
    let Ok(doc) = roxmltree::Document::parse(xml) else {
        return Err(format!(
            "STS AssumeRoleWithSAML answered HTTP {status} without XML"
        ));
    };
    let text = |name: &str| {
        doc.descendants()
            .find(|n| n.is_element() && n.tag_name().name() == name)
            .map(|n| n.text().unwrap_or("").trim().to_string())
    };
    if let Some(err) = doc
        .descendants()
        .find(|n| n.is_element() && n.tag_name().name() == "Error")
    {
        let field = |name: &str| {
            err.children()
                .find(|c| c.is_element() && c.tag_name().name() == name)
                .and_then(|c| c.text())
                .map(|t| t.trim().to_string())
                .unwrap_or_default()
        };
        let (code, message) = (field("Code"), field("Message"));
        let code = if code.is_empty() {
            format!("HTTP {status}")
        } else {
            code
        };
        return Err(if message.is_empty() {
            format!("STS AssumeRoleWithSAML failed: {code}")
        } else {
            format!("STS AssumeRoleWithSAML failed: {code}: {message}")
        });
    }
    let need = |name: &str| {
        text(name)
            .filter(|v| !v.is_empty())
            .ok_or_else(|| format!("STS AssumeRoleWithSAML answer (HTTP {status}) has no {name}"))
    };
    let access_key_id = need("AccessKeyId")?;
    let secret_access_key = need("SecretAccessKey")?;
    let session_token = need("SessionToken")?;
    let exp = need("Expiration")?;
    let expiration = super::command::parse_rfc3339(&exp)
        .ok_or_else(|| format!("STS AssumeRoleWithSAML: Expiration `{exp}` is not a time"))?;
    Ok(StsCreds {
        access_key_id,
        secret_access_key,
        session_token,
        expiration,
    })
}

/// `POST` the exchange to `endpoint` (no SigV4) and parse the answer.
pub async fn assume_role_with_saml(
    http: &reqwest::Client,
    endpoint: &str,
    role: &SamlRole,
    assertion: &str,
    duration: u64,
) -> Result<StsCreds, String> {
    let resp = http
        .post(endpoint)
        .header(
            reqwest::header::CONTENT_TYPE,
            "application/x-www-form-urlencoded; charset=utf-8",
        )
        .header(reqwest::header::ACCEPT, "application/xml")
        .body(sts_body(role, assertion, duration))
        .send()
        .await
        .map_err(|e| {
            let e = e.without_url();
            let mut m = format!("STS AssumeRoleWithSAML request failed: {e}");
            let mut src = std::error::Error::source(&e);
            while let Some(s) = src {
                m.push_str(&format!(": {s}"));
                src = s.source();
            }
            m
        })?;
    let status = resp.status().as_u16();
    let body = resp
        .text()
        .await
        .map_err(|e| format!("STS AssumeRoleWithSAML answer: {}", e.without_url()))?;
    parse_sts(status, &body)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two accounts, `Admin` in both, `ReadOnly` (under a path) in one;
    /// one value in provider-first order; a SessionDuration.
    const ASSERTION: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<samlp:Response xmlns:samlp="urn:oasis:names:tc:SAML:2.0:protocol" ID="_r1" Version="2.0">
 <saml:Assertion xmlns:saml="urn:oasis:names:tc:SAML:2.0:assertion" ID="_a1" Version="2.0">
  <saml:AttributeStatement>
   <saml:Attribute Name="https://aws.amazon.com/SAML/Attributes/RoleSessionName">
    <saml:AttributeValue>me@example.com</saml:AttributeValue>
   </saml:Attribute>
   <saml:Attribute Name="https://aws.amazon.com/SAML/Attributes/Role"
       NameFormat="urn:oasis:names:tc:SAML:2.0:attrname-format:uri">
    <saml:AttributeValue xmlns:xs="http://www.w3.org/2001/XMLSchema"
        xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xsi:type="xs:string">
      arn:aws:iam::111111111111:role/Admin,arn:aws:iam::111111111111:saml-provider/Ping
    </saml:AttributeValue>
    <saml:AttributeValue>arn:aws:iam::222222222222:saml-provider/Ping,arn:aws:iam::222222222222:role/team/ReadOnly</saml:AttributeValue>
    <saml:AttributeValue>arn:aws:iam::222222222222:role/Admin,arn:aws:iam::222222222222:saml-provider/Ping</saml:AttributeValue>
   </saml:Attribute>
   <saml:Attribute Name="https://aws.amazon.com/SAML/Attributes/SessionDuration">
    <saml:AttributeValue>28800</saml:AttributeValue>
   </saml:Attribute>
  </saml:AttributeStatement>
 </saml:Assertion>
</samlp:Response>"#;

    fn parsed() -> Assertion {
        let b64 = base64::engine::general_purpose::STANDARD.encode(ASSERTION);
        // Line breaks in the posted value are ignored.
        let wrapped: String = b64
            .as_bytes()
            .chunks(76)
            .map(|c| std::str::from_utf8(c).unwrap())
            .collect::<Vec<_>>()
            .join("\n");
        parse_assertion(&decode_assertion(&wrapped).unwrap()).unwrap()
    }

    #[test]
    fn roles_and_duration_are_read() {
        let a = parsed();
        let short: Vec<String> = a.roles.iter().map(SamlRole::short).collect();
        assert_eq!(
            short,
            [
                "111111111111/Admin",
                "222222222222/ReadOnly",
                "222222222222/Admin"
            ]
        );
        assert_eq!(
            a.roles[1].role_arn,
            "arn:aws:iam::222222222222:role/team/ReadOnly"
        );
        assert_eq!(
            a.roles[1].principal_arn,
            "arn:aws:iam::222222222222:saml-provider/Ping"
        );
        assert_eq!(a.session_duration, Some(28800));

        assert_eq!(
            decode_assertion("not base64!").unwrap_err(),
            "the SAMLResponse Ping sent is not base64"
        );
        assert!(parse_assertion("<x").unwrap_err().contains("is not XML"));
        assert_eq!(
            parse_assertion("<Response><Attribute Name=\"other\"/></Response>").unwrap_err(),
            format!("the SAML assertion offers no AWS role (no {ROLE_ATTR} attribute)")
        );
        assert!(
            parse_assertion("<Response><EncryptedAssertion/></Response>")
                .unwrap_err()
                .contains("encrypted")
        );
        assert!(
            parse_assertion(&format!(
                "<Response><Attribute Name=\"{ROLE_ATTR}\"><AttributeValue>junk</AttributeValue></Attribute></Response>"
            ))
            .unwrap_err()
            .contains("not `role-arn,provider-arn`")
        );
    }

    #[test]
    fn the_role_is_picked_by_name_arn_or_account() {
        let a = parsed();
        let pick =
            |r: Option<&str>, acc: Option<&str>| pick_role(&a.roles, r, acc).map(SamlRole::short);
        // By name (case ignored; a path's last segment or the whole path).
        assert_eq!(
            pick(Some("readonly"), None).unwrap(),
            "222222222222/ReadOnly"
        );
        assert_eq!(
            pick(Some("team/ReadOnly"), None).unwrap(),
            "222222222222/ReadOnly"
        );
        // By ARN.
        assert_eq!(
            pick(Some("arn:aws:iam::222222222222:role/Admin"), None).unwrap(),
            "222222222222/Admin"
        );
        // By account only, and name + account.
        assert_eq!(
            pick(None, Some("111111111111")).unwrap(),
            "111111111111/Admin"
        );
        assert_eq!(
            pick(Some("Admin"), Some("2222-2222-2222")).unwrap(),
            "222222222222/Admin"
        );
        // Ambiguous: a name in two accounts, an account with two roles,
        // nothing set.
        assert_eq!(
            pick(Some("Admin"), None).unwrap_err(),
            "2 roles in the SAML assertion match: set CLOUD_ROLE (a role name or ARN) and \
             CLOUD_ACCOUNT to pick one: 111111111111/Admin, 222222222222/Admin"
        );
        assert!(
            pick(None, Some("222222222222"))
                .unwrap_err()
                .starts_with("2 roles")
        );
        assert_eq!(
            pick(None, None).unwrap_err(),
            "the SAML assertion offers 3 roles: set CLOUD_ROLE (a role name or ARN) and/or \
             CLOUD_ACCOUNT to pick one: 111111111111/Admin, 222222222222/ReadOnly, \
             222222222222/Admin"
        );
        // No match: the keys named, the offer listed.
        assert_eq!(
            pick(Some("ReadOnly"), Some("111111111111")).unwrap_err(),
            "no role in the SAML assertion matches CLOUD_ROLE and CLOUD_ACCOUNT; offered: \
             111111111111/Admin, 222222222222/ReadOnly, 222222222222/Admin"
        );
        assert!(
            pick(None, Some("333333333333"))
                .unwrap_err()
                .starts_with("no role in the SAML assertion matches CLOUD_ACCOUNT;")
        );
        // One role offered, nothing set: that one.
        let one = &a.roles[..1];
        assert_eq!(
            pick_role(one, None, None).unwrap().short(),
            "111111111111/Admin"
        );
    }

    #[test]
    fn the_duration_prefers_the_ttl_then_the_assertion() {
        assert_eq!(duration_seconds(Some(1800), Some(28800)), 1800);
        assert_eq!(duration_seconds(None, Some(28800)), 28800);
        assert_eq!(duration_seconds(None, None), 3600);
        assert_eq!(duration_seconds(Some(60), None), 900, "STS's floor");
        assert_eq!(duration_seconds(None, Some(100_000)), 43_200);
        let a = parsed();
        let body = sts_body(&a.roles[0], "AB+/=", 900);
        assert_eq!(
            body,
            "Action=AssumeRoleWithSAML&Version=2011-06-15\
             &RoleArn=arn%3Aaws%3Aiam%3A%3A111111111111%3Arole%2FAdmin\
             &PrincipalArn=arn%3Aaws%3Aiam%3A%3A111111111111%3Asaml-provider%2FPing\
             &SAMLAssertion=AB%2B%2F%3D&DurationSeconds=900"
        );
    }

    #[test]
    fn sts_answers_parse() {
        let ok = r#"<AssumeRoleWithSAMLResponse xmlns="https://sts.amazonaws.com/doc/2011-06-15/">
  <AssumeRoleWithSAMLResult>
    <Issuer>https://sso.example.com/idp</Issuer>
    <Credentials>
      <SessionToken>FwoGZXIvYXdzEXAMPLE</SessionToken>
      <SecretAccessKey>wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY</SecretAccessKey>
      <Expiration>2026-10-01T13:30:00.123Z</Expiration>
      <AccessKeyId>ASIAEXAMPLE</AccessKeyId>
    </Credentials>
  </AssumeRoleWithSAMLResult>
  <ResponseMetadata><RequestId>r</RequestId></ResponseMetadata>
</AssumeRoleWithSAMLResponse>"#;
        let c = parse_sts(200, ok).unwrap();
        assert_eq!(c.access_key_id, "ASIAEXAMPLE");
        assert_eq!(
            c.secret_access_key,
            "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY"
        );
        assert_eq!(c.session_token, "FwoGZXIvYXdzEXAMPLE");
        assert_eq!(
            Some(c.expiration),
            super::super::command::parse_rfc3339("2026-10-01T13:30:00Z")
        );
        assert!(!format!("{c:?}").contains("EXAMPLEKEY"));

        let err = r#"<ErrorResponse xmlns="https://sts.amazonaws.com/doc/2011-06-15/">
  <Error><Type>Sender</Type><Code>InvalidIdentityToken</Code>
  <Message>Specified provider doesn't exist</Message></Error><RequestId>r</RequestId>
</ErrorResponse>"#;
        assert_eq!(
            parse_sts(400, err).unwrap_err(),
            "STS AssumeRoleWithSAML failed: InvalidIdentityToken: Specified provider doesn't exist"
        );
        assert_eq!(
            parse_sts(
                400,
                "<ErrorResponse><Error><Code>Throttling</Code></Error></ErrorResponse>"
            )
            .unwrap_err(),
            "STS AssumeRoleWithSAML failed: Throttling"
        );
        assert_eq!(
            parse_sts(503, "Service Unavailable").unwrap_err(),
            "STS AssumeRoleWithSAML answered HTTP 503 without XML"
        );
        assert_eq!(
            parse_sts(200, "<AssumeRoleWithSAMLResponse/>").unwrap_err(),
            "STS AssumeRoleWithSAML answer (HTTP 200) has no AccessKeyId"
        );
    }
}
