//! What every client call gets ([`Access`]) and the signed-HTTPS glue
//! S3 and DynamoDB share ([`AwsRequest`]).

use std::sync::OnceLock;
use std::time::{Duration, SystemTime};

use crate::auth::sigv4::{self, AmzTime};
use crate::auth::{CloudEnv, Creds};

/// A client call's result; the error is one line for the status row.
pub type CloudResult<T> = Result<T, String>;

/// The profile's variables and, when the call needs them, credentials
/// (fetched through the session's `CredCache` on the worker, just
/// before the call).
#[derive(Clone, Debug)]
pub struct Access {
    pub env: CloudEnv,
    pub creds: Option<Creds>,
}

impl Access {
    /// The credentials, or why the call can't be signed.
    pub fn creds(&self) -> CloudResult<&Creds> {
        self.creds
            .as_ref()
            .ok_or_else(|| "no credentials for this call".to_string())
    }

    /// The region: the credentials', else the profile's.
    pub fn region(&self) -> &str {
        self.creds
            .as_ref()
            .map(|c| c.region.as_str())
            .or_else(|| self.env.region())
            .unwrap_or("")
    }

    /// The region a `service` call is signed for and sent to: the
    /// profile's per-service override (`AWS_S3_REGION`,
    /// `AWS_DYNAMODB_REGION`), else [`Access::region`].
    pub fn region_for(&self, service: &str) -> &str {
        self.env
            .service_region(service)
            .unwrap_or_else(|| self.region())
    }
}

/// Split `http[s]://host[:port][/path]` into scheme, host and path
/// prefix (without a trailing `/`).
pub fn split_endpoint(url: &str) -> CloudResult<(String, String, String)> {
    let (scheme, rest) = url
        .split_once("://")
        .ok_or_else(|| format!("endpoint `{url}`: want http://host or https://host"))?;
    if scheme != "http" && scheme != "https" {
        return Err(format!("endpoint `{url}`: want http or https"));
    }
    let (host, path) = match rest.find('/') {
        Some(i) => (&rest[..i], rest[i..].trim_end_matches('/')),
        None => (rest, ""),
    };
    if host.is_empty() {
        return Err(format!("endpoint `{url}`: no host"));
    }
    Ok((scheme.into(), host.into(), path.into()))
}

/// One request to an AWS JSON / REST API, before signing.
#[derive(Clone, Debug)]
pub struct AwsRequest {
    pub method: &'static str,
    pub scheme: String,
    /// `host[:port]`.
    pub host: String,
    /// The encoded path (`/` for none).
    pub path: String,
    /// Raw query pairs.
    pub query: Vec<(String, String)>,
    /// Headers to send and sign.
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    /// The SigV4 service name (`s3`, `dynamodb`).
    pub service: &'static str,
}

impl AwsRequest {
    /// The URL, query in canonical order (so the wire and the signature
    /// agree byte for byte).
    pub fn url(&self) -> String {
        let q = sigv4::canonical_query(&self.query);
        if q.is_empty() {
            format!("{}://{}{}", self.scheme, self.host, self.path)
        } else {
            format!("{}://{}{}?{q}", self.scheme, self.host, self.path)
        }
    }

    /// Every header the request carries once signed at `t`: its own,
    /// `host`, `x-amz-content-sha256` (S3 requires it; harmless
    /// elsewhere), `x-amz-date`, the session token, `authorization`.
    pub fn signed_headers(
        &self,
        creds: &Creds,
        region: &str,
        t: SystemTime,
    ) -> Vec<(String, String)> {
        self.signed_headers_for(&self.path, creds, region, t)
    }

    /// The path SigV4 signs for a REST API other than S3: each segment
    /// encoded twice (the wire path is encoded once), so `my%3Afn` signs
    /// as `my%253Afn`. Lambda needs it for an ARN as the function name.
    pub fn double_encoded_path(&self) -> String {
        sigv4::uri_encode(&self.path, true)
    }

    /// [`AwsRequest::signed_headers`] signing `canonical_path` as the path
    /// (the wire keeps `self.path`).
    pub fn signed_headers_for(
        &self,
        canonical_path: &str,
        creds: &Creds,
        region: &str,
        t: SystemTime,
    ) -> Vec<(String, String)> {
        let payload_hash = sigv4::sha256_hex(&self.body);
        let mut headers = self.headers.clone();
        headers.push(("x-amz-content-sha256".into(), payload_hash.clone()));
        let req = sigv4::Request {
            method: self.method,
            host: &self.host,
            path: canonical_path,
            query: self.query.clone(),
            headers: headers.clone(),
            payload_hash,
        };
        let signed = sigv4::sign(creds.key(), region, self.service, &req, &AmzTime::at(t));
        headers.push(("host".into(), self.host.clone()));
        headers.extend(signed.headers);
        headers
    }

    /// Sign now and send; `(status, headers, body)`. `limit` caps how
    /// much of the body is read.
    pub async fn send(
        self,
        creds: &Creds,
        region: &str,
        limit: usize,
    ) -> CloudResult<(u16, reqwest::header::HeaderMap, Vec<u8>)> {
        let canonical = self.path.clone();
        self.send_signing(&canonical, creds, region, limit).await
    }

    /// [`AwsRequest::send`] for a REST API that signs the path encoded
    /// twice ([`AwsRequest::double_encoded_path`]: Lambda).
    pub async fn send_double_encoded(
        self,
        creds: &Creds,
        region: &str,
        limit: usize,
    ) -> CloudResult<(u16, reqwest::header::HeaderMap, Vec<u8>)> {
        let canonical = self.double_encoded_path();
        self.send_signing(&canonical, creds, region, limit).await
    }

    async fn send_signing(
        self,
        canonical_path: &str,
        creds: &Creds,
        region: &str,
        limit: usize,
    ) -> CloudResult<(u16, reqwest::header::HeaderMap, Vec<u8>)> {
        let client = http_client()?;
        let method =
            reqwest::Method::from_bytes(self.method.as_bytes()).map_err(|e| e.to_string())?;
        let mut rb = client.request(method, self.url());
        for (k, v) in self.signed_headers_for(canonical_path, creds, region, SystemTime::now()) {
            rb = rb.header(k, v);
        }
        if !self.body.is_empty() {
            rb = rb.body(self.body);
        }
        let mut resp = rb
            .send()
            .await
            .map_err(|e| format!("{}: {e}", self.service))?;
        let status = resp.status().as_u16();
        let headers = resp.headers().clone();
        let mut body = Vec::new();
        while let Some(chunk) = resp.chunk().await.map_err(|e| e.to_string())? {
            let room = limit.saturating_sub(body.len());
            body.extend_from_slice(&chunk[..chunk.len().min(room)]);
            if body.len() >= limit {
                break;
            }
        }
        Ok((status, headers, body))
    }
}

/// The process-wide HTTPS client, built on first use (on a worker, never
/// at start-up): a client owns a TLS root store and a connection pool.
pub fn http_client() -> CloudResult<reqwest::Client> {
    static CLIENT: OnceLock<Result<reqwest::Client, String>> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(10))
                .timeout(Duration::from_secs(60))
                .build()
                .map_err(|e| e.to_string())
        })
        .clone()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::CredKind;

    #[test]
    fn endpoints_split() {
        assert_eq!(
            split_endpoint("http://localhost:9000").unwrap(),
            ("http".into(), "localhost:9000".into(), "".into())
        );
        assert_eq!(
            split_endpoint("https://x.example/base/").unwrap(),
            ("https".into(), "x.example".into(), "/base".into())
        );
        assert!(split_endpoint("localhost:9000").is_err());
        assert!(split_endpoint("ftp://x").is_err());
    }

    #[test]
    fn signed_request_carries_what_it_signed() {
        let creds = Creds {
            access_key_id: "AKIDEXAMPLE".into(),
            secret_access_key: "s".into(),
            session_token: Some("tok".into()),
            region: "us-east-1".into(),
            expires_at: None,
            kind: CredKind::Static,
            stored: false,
        };
        let r = AwsRequest {
            method: "GET",
            scheme: "https".into(),
            host: "b.s3.us-east-1.amazonaws.com".into(),
            path: "/a%20b/c".into(),
            query: vec![
                ("prefix".into(), "x y".into()),
                ("list-type".into(), "2".into()),
            ],
            headers: vec![],
            body: vec![],
            service: "s3",
        };
        assert_eq!(
            r.url(),
            "https://b.s3.us-east-1.amazonaws.com/a%20b/c?list-type=2&prefix=x%20y"
        );
        let h = r.signed_headers(&creds, "us-east-1", SystemTime::UNIX_EPOCH);
        let get = |k: &str| h.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
        assert_eq!(get("x-amz-content-sha256"), Some(sigv4::EMPTY_SHA256));
        assert_eq!(get("x-amz-security-token"), Some("tok"));
        assert_eq!(get("x-amz-date"), Some("19700101T000000Z"));
        assert_eq!(get("host"), Some("b.s3.us-east-1.amazonaws.com"));
        let auth = get("authorization").unwrap();
        assert!(
            auth.contains(
                "SignedHeaders=host;x-amz-content-sha256;x-amz-date;x-amz-security-token"
            ),
            "{auth}"
        );
        assert!(auth.contains("/19700101/us-east-1/s3/aws4_request"));
    }

    fn creds_for(env: &CloudEnv) -> Creds {
        use crate::auth::{CredentialSource, StaticKeys};
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(StaticKeys.credentials(env))
            .unwrap()
    }

    fn header<'a>(h: &'a [(String, String)], k: &str) -> Option<&'a str> {
        h.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str())
    }

    /// `AWS_DEFAULT_REGION` alone is the region; `AWS_S3_REGION` /
    /// `AWS_DYNAMODB_REGION` override it per service - both the endpoint
    /// host and the signed scope; static keys carry `AWS_SESSION_TOKEN`
    /// into the signed request.
    #[test]
    fn regions_per_service_and_the_session_token() {
        let pairs = |v: &[(&str, &str)]| {
            v.iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect::<Vec<_>>()
        };
        let keys = [
            ("AWS_ACCESS_KEY_ID", "AKIDEXAMPLE"),
            ("AWS_SECRET_ACCESS_KEY", "secret"),
            ("AWS_SESSION_TOKEN", "session-tok"),
        ];
        // The alias alone.
        let mut v = pairs(&keys);
        v.extend(pairs(&[("AWS_DEFAULT_REGION", "eu-central-1")]));
        let env = CloudEnv::new("dev", v, vec![]);
        let creds = creds_for(&env);
        assert_eq!(creds.region, "eu-central-1");
        assert_eq!(creds.session_token.as_deref(), Some("session-tok"));
        let a = Access {
            env,
            creds: Some(creds.clone()),
        };
        let r = crate::s3::request(&a, "GET", "logs", "").unwrap();
        assert_eq!(r.host, "logs.s3.eu-central-1.amazonaws.com");
        let h = r.signed_headers(&creds, a.region_for("s3"), SystemTime::UNIX_EPOCH);
        assert_eq!(header(&h, "x-amz-security-token"), Some("session-tok"));
        assert!(
            header(&h, "authorization")
                .unwrap()
                .contains("/19700101/eu-central-1/s3/aws4_request")
        );

        // Per-service overrides.
        let mut v = pairs(&keys);
        v.extend(pairs(&[
            ("AWS_REGION", "us-east-1"),
            ("AWS_S3_REGION", "us-west-2"),
            ("AWS_DYNAMODB_REGION", "ap-south-1"),
        ]));
        let env = CloudEnv::new("dev", v, vec![]);
        let creds = creds_for(&env);
        let a = Access {
            env,
            creds: Some(creds.clone()),
        };
        assert_eq!(a.region(), "us-east-1");
        assert_eq!(a.region_for("s3"), "us-west-2");
        assert_eq!(a.region_for("dynamodb"), "ap-south-1");
        assert_eq!(a.region_for("elasticache"), "us-east-1");
        let s3 = crate::s3::request(&a, "GET", "logs", "k").unwrap();
        assert_eq!(s3.host, "logs.s3.us-west-2.amazonaws.com");
        let h = s3.signed_headers(&creds, a.region_for(s3.service), SystemTime::UNIX_EPOCH);
        assert_eq!(header(&h, "host"), Some("logs.s3.us-west-2.amazonaws.com"));
        assert!(
            header(&h, "authorization")
                .unwrap()
                .contains("/19700101/us-west-2/s3/aws4_request")
        );
        let ddb = crate::dynamo::request(&a, "Scan", &serde_json::json!({})).unwrap();
        assert_eq!(ddb.host, "dynamodb.ap-south-1.amazonaws.com");
        let h = ddb.signed_headers(&creds, a.region_for(ddb.service), SystemTime::UNIX_EPOCH);
        assert_eq!(
            header(&h, "host"),
            Some("dynamodb.ap-south-1.amazonaws.com")
        );
        assert!(
            header(&h, "authorization")
                .unwrap()
                .contains("/19700101/ap-south-1/dynamodb/aws4_request")
        );
        // The overrides are profile keys (a change resets the views).
        for k in ["AWS_DEFAULT_REGION", "AWS_S3_REGION", "AWS_DYNAMODB_REGION"] {
            assert!(crate::auth::PROFILE_KEYS.contains(&k), "{k}");
        }
    }
}
