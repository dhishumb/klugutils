//! S3 over its REST API (XML listings), signed with SigV4.
//!
//! Endpoint: `https://<bucket>.s3.<region>.amazonaws.com` (virtual-hosted;
//! path-style for a bucket name with a dot, whose TLS name wouldn't
//! match), or `S3_ENDPOINT` (MinIO, LocalStack: always path-style).
//! XML is parsed with `roxmltree` (already in the tree via resvg).

use crate::auth::BoxFut;
use crate::auth::sigv4::uri_encode;
use crate::aws::{Access, AwsRequest, CloudResult, split_endpoint};

/// One bucket.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bucket {
    pub name: String,
    pub created: String,
}

/// One object in a listing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct S3Object {
    pub key: String,
    pub size: u64,
    pub modified: String,
    pub etag: String,
}

/// One page of `ListObjectsV2`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ListPage {
    /// Common prefixes (`dir/`), when listed with a delimiter.
    pub prefixes: Vec<String>,
    pub objects: Vec<S3Object>,
    /// The continuation token for the next page, if truncated.
    pub next: Option<String>,
}

/// `HEAD` of an object.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ObjectMeta {
    pub size: u64,
    pub content_type: Option<String>,
    pub modified: Option<String>,
    pub etag: Option<String>,
}

/// Largest body `put` sends (a single small PUT; no multipart here).
pub const PUT_LIMIT: usize = 5 * 1024 * 1024;

/// The S3 operations the view uses.
pub trait ObjectStore: Send + Sync {
    /// `ListBuckets`.
    fn list_buckets<'a>(&'a self, a: &'a Access) -> BoxFut<'a, CloudResult<Vec<Bucket>>>;
    /// `ListObjectsV2` under `prefix`, grouped by `delimiter`, from `token`.
    fn list<'a>(
        &'a self,
        a: &'a Access,
        bucket: &'a str,
        prefix: &'a str,
        delimiter: Option<&'a str>,
        token: Option<&'a str>,
    ) -> BoxFut<'a, CloudResult<ListPage>>;
    /// `HeadObject`.
    fn head<'a>(
        &'a self,
        a: &'a Access,
        bucket: &'a str,
        key: &'a str,
    ) -> BoxFut<'a, CloudResult<ObjectMeta>>;
    /// `GetObject` of bytes `start .. start + len`.
    fn get_range<'a>(
        &'a self,
        a: &'a Access,
        bucket: &'a str,
        key: &'a str,
        start: u64,
        len: u64,
    ) -> BoxFut<'a, CloudResult<Vec<u8>>>;
    /// `PutObject` of a small body (at most [`PUT_LIMIT`]).
    fn put<'a>(
        &'a self,
        a: &'a Access,
        bucket: &'a str,
        key: &'a str,
        body: Vec<u8>,
    ) -> BoxFut<'a, CloudResult<()>>;
    /// `DeleteObject`.
    fn delete<'a>(
        &'a self,
        a: &'a Access,
        bucket: &'a str,
        key: &'a str,
    ) -> BoxFut<'a, CloudResult<()>>;
    /// `ListObjectsV2` of `bucket` for at most one key (`kludge cloud
    /// check` on a configured bucket): how many entries came back.
    fn probe<'a>(&'a self, a: &'a Access, bucket: &'a str) -> BoxFut<'a, CloudResult<usize>> {
        Box::pin(async move {
            let p = self.list(a, bucket, "", None, None).await?;
            Ok(p.objects.len().min(1))
        })
    }
}

fn child_text<'a>(n: roxmltree::Node<'a, 'a>, name: &str) -> Option<&'a str> {
    n.children()
        .find(|c| c.is_element() && c.tag_name().name() == name)
        .and_then(|c| c.text())
}

fn doc(xml: &str) -> CloudResult<roxmltree::Document<'_>> {
    roxmltree::Document::parse(xml).map_err(|e| format!("s3: bad XML: {e}"))
}

/// Parse a `ListAllMyBucketsResult`.
pub fn parse_buckets(xml: &str) -> CloudResult<Vec<Bucket>> {
    let d = doc(xml)?;
    Ok(d.descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "Bucket")
        .map(|b| Bucket {
            name: child_text(b, "Name").unwrap_or_default().to_string(),
            created: child_text(b, "CreationDate")
                .unwrap_or_default()
                .to_string(),
        })
        .collect())
}

/// Parse a `ListBucketResult` (ListObjectsV2).
pub fn parse_list(xml: &str) -> CloudResult<ListPage> {
    let d = doc(xml)?;
    let root = d.root_element();
    let mut page = ListPage::default();
    for n in root.children().filter(|n| n.is_element()) {
        match n.tag_name().name() {
            "Contents" => page.objects.push(S3Object {
                key: child_text(n, "Key").unwrap_or_default().to_string(),
                size: child_text(n, "Size")
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(0),
                modified: child_text(n, "LastModified")
                    .unwrap_or_default()
                    .to_string(),
                etag: child_text(n, "ETag")
                    .unwrap_or_default()
                    .trim_matches('"')
                    .to_string(),
            }),
            "CommonPrefixes" => {
                if let Some(p) = child_text(n, "Prefix") {
                    page.prefixes.push(p.to_string());
                }
            }
            _ => {}
        }
    }
    let truncated = child_text(root, "IsTruncated") == Some("true");
    page.next = child_text(root, "NextContinuationToken")
        .filter(|_| truncated)
        .map(str::to_string);
    Ok(page)
}

/// `Code: Message` from an S3 `<Error>` body.
pub fn parse_error(xml: &str) -> Option<String> {
    let d = roxmltree::Document::parse(xml).ok()?;
    let root = d.root_element();
    (root.tag_name().name() == "Error").then(|| {
        format!(
            "{}: {}",
            child_text(root, "Code").unwrap_or("Error"),
            child_text(root, "Message").unwrap_or("")
        )
    })
}

/// The status line of a failed call: `s3 <status> <what>: <Code>:
/// <Message> (request id <id>)` - the request id from the
/// `x-amz-request-id` header, else the error body's `<RequestId>`. No
/// secret is in any of it.
pub fn error_line(status: u16, what: &str, body: &str, header_id: Option<&str>) -> String {
    let why = parse_error(body).unwrap_or_else(|| body.lines().next().unwrap_or("").to_string());
    let body_id = roxmltree::Document::parse(body).ok().and_then(|d| {
        let root = d.root_element();
        (root.tag_name().name() == "Error")
            .then(|| child_text(root, "RequestId").map(str::to_string))
            .flatten()
    });
    let id = header_id
        .map(str::to_string)
        .or(body_id)
        .filter(|i| !i.trim().is_empty());
    match id {
        Some(id) => format!("s3 {status} {what}: {why} (request id {id})"),
        None => format!("s3 {status} {what}: {why}"),
    }
}

/// The request for `bucket` / `key` (either may be empty) at `a`'s
/// endpoint.
pub fn request(
    a: &Access,
    method: &'static str,
    bucket: &str,
    key: &str,
) -> CloudResult<AwsRequest> {
    let region = a.region_for("s3");
    let enc_key = uri_encode(key, true);
    let (scheme, host, path) = match a.env.get("S3_ENDPOINT") {
        Some(ep) => {
            let (scheme, host, base) = split_endpoint(ep)?;
            let mut path = base;
            if !bucket.is_empty() {
                path.push('/');
                path.push_str(&uri_encode(bucket, false));
                if !key.is_empty() {
                    path.push('/');
                    path.push_str(&enc_key);
                }
            }
            (scheme, host, path)
        }
        None => {
            if region.is_empty() {
                return Err("set AWS_REGION in the profile".into());
            }
            let base = format!("s3.{region}.amazonaws.com");
            if bucket.is_empty() {
                ("https".into(), base, String::new())
            } else if bucket.contains('.') {
                let mut p = format!("/{}", uri_encode(bucket, false));
                if !key.is_empty() {
                    p.push('/');
                    p.push_str(&enc_key);
                }
                ("https".into(), base, p)
            } else {
                (
                    "https".into(),
                    format!("{bucket}.{base}"),
                    format!("/{enc_key}"),
                )
            }
        }
    };
    Ok(AwsRequest {
        method,
        scheme,
        host,
        path: if path.is_empty() { "/".into() } else { path },
        query: Vec::new(),
        headers: Vec::new(),
        body: Vec::new(),
        service: "s3",
    })
}

/// The `ListObjectsV2` request.
pub fn list_request(
    a: &Access,
    bucket: &str,
    prefix: &str,
    delimiter: Option<&str>,
    token: Option<&str>,
) -> CloudResult<AwsRequest> {
    let mut r = request(a, "GET", bucket, "")?;
    r.query.push(("list-type".into(), "2".into()));
    r.query.push(("max-keys".into(), "1000".into()));
    if !prefix.is_empty() {
        r.query.push(("prefix".into(), prefix.into()));
    }
    if let Some(d) = delimiter {
        r.query.push(("delimiter".into(), d.into()));
    }
    if let Some(t) = token {
        r.query.push(("continuation-token".into(), t.into()));
    }
    Ok(r)
}

/// Listings and error bodies are read up to this much.
const XML_LIMIT: usize = 16 * 1024 * 1024;

/// The real client.
#[derive(Default)]
pub struct RealS3;

async fn call(
    a: &Access,
    r: AwsRequest,
    limit: usize,
) -> CloudResult<(reqwest::header::HeaderMap, Vec<u8>)> {
    let creds = a.creds()?;
    let what = format!("{} {}", r.method, r.path);
    let (status, headers, body) = r.send(creds, a.region_for("s3"), limit).await?;
    if !(200..300).contains(&status) {
        let text = String::from_utf8_lossy(&body);
        let id = header(&headers, "x-amz-request-id");
        return Err(error_line(status, &what, &text, id.as_deref()));
    }
    Ok((headers, body))
}

fn header(h: &reqwest::header::HeaderMap, name: &str) -> Option<String> {
    h.get(name)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
}

impl ObjectStore for RealS3 {
    fn list_buckets<'a>(&'a self, a: &'a Access) -> BoxFut<'a, CloudResult<Vec<Bucket>>> {
        Box::pin(async move {
            let (_, body) = call(a, request(a, "GET", "", "")?, XML_LIMIT).await?;
            parse_buckets(&String::from_utf8_lossy(&body))
        })
    }

    fn list<'a>(
        &'a self,
        a: &'a Access,
        bucket: &'a str,
        prefix: &'a str,
        delimiter: Option<&'a str>,
        token: Option<&'a str>,
    ) -> BoxFut<'a, CloudResult<ListPage>> {
        Box::pin(async move {
            let r = list_request(a, bucket, prefix, delimiter, token)?;
            let (_, body) = call(a, r, XML_LIMIT).await?;
            parse_list(&String::from_utf8_lossy(&body))
        })
    }

    fn head<'a>(
        &'a self,
        a: &'a Access,
        bucket: &'a str,
        key: &'a str,
    ) -> BoxFut<'a, CloudResult<ObjectMeta>> {
        Box::pin(async move {
            let (h, _) = call(a, request(a, "HEAD", bucket, key)?, 0).await?;
            Ok(ObjectMeta {
                size: header(&h, "content-length")
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(0),
                content_type: header(&h, "content-type"),
                modified: header(&h, "last-modified"),
                etag: header(&h, "etag").map(|e| e.trim_matches('"').to_string()),
            })
        })
    }

    fn get_range<'a>(
        &'a self,
        a: &'a Access,
        bucket: &'a str,
        key: &'a str,
        start: u64,
        len: u64,
    ) -> BoxFut<'a, CloudResult<Vec<u8>>> {
        Box::pin(async move {
            let mut r = request(a, "GET", bucket, key)?;
            let end = start + len.max(1) - 1;
            r.headers
                .push(("range".into(), format!("bytes={start}-{end}")));
            let (_, body) = call(a, r, len as usize).await?;
            Ok(body)
        })
    }

    fn put<'a>(
        &'a self,
        a: &'a Access,
        bucket: &'a str,
        key: &'a str,
        body: Vec<u8>,
    ) -> BoxFut<'a, CloudResult<()>> {
        Box::pin(async move {
            if body.len() > PUT_LIMIT {
                return Err(format!(
                    "s3: put is for small objects (at most {PUT_LIMIT} bytes)"
                ));
            }
            let mut r = request(a, "PUT", bucket, key)?;
            r.headers
                .push(("content-length".into(), body.len().to_string()));
            r.body = body;
            call(a, r, XML_LIMIT).await.map(|_| ())
        })
    }

    fn delete<'a>(
        &'a self,
        a: &'a Access,
        bucket: &'a str,
        key: &'a str,
    ) -> BoxFut<'a, CloudResult<()>> {
        Box::pin(async move {
            call(a, request(a, "DELETE", bucket, key)?, XML_LIMIT)
                .await
                .map(|_| ())
        })
    }

    fn probe<'a>(&'a self, a: &'a Access, bucket: &'a str) -> BoxFut<'a, CloudResult<usize>> {
        Box::pin(async move {
            let r = probe_request(a, bucket)?;
            let (_, body) = call(a, r, XML_LIMIT).await?;
            Ok(parse_list(&String::from_utf8_lossy(&body))?.objects.len())
        })
    }
}

/// The `ListObjectsV2` request for at most one key of `bucket`.
pub fn probe_request(a: &Access, bucket: &str) -> CloudResult<AwsRequest> {
    let mut r = request(a, "GET", bucket, "")?;
    r.query.push(("list-type".into(), "2".into()));
    r.query.push(("max-keys".into(), "1".into()));
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::CloudEnv;

    const BUCKETS: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<ListAllMyBucketsResult xmlns="http://s3.amazonaws.com/doc/2006-03-01/">
  <Owner><ID>abc</ID><DisplayName>me</DisplayName></Owner>
  <Buckets>
    <Bucket><Name>logs</Name><CreationDate>2024-01-02T03:04:05.000Z</CreationDate></Bucket>
    <Bucket><Name>site.example</Name><CreationDate>2023-05-06T07:08:09.000Z</CreationDate></Bucket>
  </Buckets>
</ListAllMyBucketsResult>"#;

    const PAGE1: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<ListBucketResult xmlns="http://s3.amazonaws.com/doc/2006-03-01/">
  <Name>logs</Name><Prefix>2024/</Prefix><KeyCount>3</KeyCount><MaxKeys>1000</MaxKeys>
  <Delimiter>/</Delimiter><IsTruncated>true</IsTruncated>
  <NextContinuationToken>1ueGcxLPRx1Tr/XYExHnhbYLgveDs2J/wm36Hy4vbOwM=</NextContinuationToken>
  <Contents>
    <Key>2024/app &amp; web.log</Key><LastModified>2024-02-01T00:00:00.000Z</LastModified>
    <ETag>&quot;9b2cf535f27731c974343645a3985328&quot;</ETag><Size>1234</Size><StorageClass>STANDARD</StorageClass>
  </Contents>
  <CommonPrefixes><Prefix>2024/01/</Prefix></CommonPrefixes>
  <CommonPrefixes><Prefix>2024/02/</Prefix></CommonPrefixes>
</ListBucketResult>"#;

    const PAGE2: &str = r#"<ListBucketResult xmlns="http://s3.amazonaws.com/doc/2006-03-01/">
  <Name>logs</Name><IsTruncated>false</IsTruncated>
  <Contents><Key>2024/z.log</Key><Size>7</Size><LastModified>x</LastModified><ETag>"e"</ETag></Contents>
</ListBucketResult>"#;

    /// Plan test 4 (S3 half): the fixtures parse into the trait types,
    /// with the continuation token only while truncated.
    #[test]
    fn list_fixtures_parse_with_pagination() {
        let b = parse_buckets(BUCKETS).unwrap();
        assert_eq!(b.len(), 2);
        assert_eq!(b[0].name, "logs");
        assert_eq!(b[1].created, "2023-05-06T07:08:09.000Z");

        let p = parse_list(PAGE1).unwrap();
        assert_eq!(p.prefixes, vec!["2024/01/", "2024/02/"]);
        assert_eq!(p.objects.len(), 1);
        assert_eq!(p.objects[0].key, "2024/app & web.log");
        assert_eq!(p.objects[0].size, 1234);
        assert_eq!(p.objects[0].etag, "9b2cf535f27731c974343645a3985328");
        assert_eq!(
            p.next.as_deref(),
            Some("1ueGcxLPRx1Tr/XYExHnhbYLgveDs2J/wm36Hy4vbOwM=")
        );
        let p2 = parse_list(PAGE2).unwrap();
        assert_eq!(p2.next, None);
        assert_eq!(p2.objects[0].size, 7);

        assert_eq!(
            parse_error("<Error><Code>AccessDenied</Code><Message>Access Denied</Message></Error>")
                .as_deref(),
            Some("AccessDenied: Access Denied")
        );
        assert!(parse_list("<nope").is_err());
    }

    /// A failed call names the AWS code and the request id (the header's,
    /// else the body's), never more than the error body says.
    #[test]
    fn error_lines_carry_the_code_and_request_id() {
        let body = "<Error><Code>AccessDenied</Code><Message>Access Denied</Message><RequestId>REQ123</RequestId><HostId>h</HostId></Error>";
        assert_eq!(
            error_line(403, "GET /", body, None),
            "s3 403 GET /: AccessDenied: Access Denied (request id REQ123)"
        );
        assert_eq!(
            error_line(403, "GET /", body, Some("HDR9")),
            "s3 403 GET /: AccessDenied: Access Denied (request id HDR9)"
        );
        assert_eq!(error_line(404, "HEAD /k", "", None), "s3 404 HEAD /k: ");
        let a = access(&[]);
        assert_eq!(
            probe_request(&a, "logs").unwrap().url(),
            "https://logs.s3.eu-west-1.amazonaws.com/?list-type=2&max-keys=1"
        );
    }

    fn access(extra: &[(&str, &str)]) -> Access {
        let mut env = vec![("AWS_REGION".to_string(), "eu-west-1".to_string())];
        env.extend(extra.iter().map(|(k, v)| (k.to_string(), v.to_string())));
        Access {
            env: CloudEnv::new("dev", env, vec![]),
            creds: None,
        }
    }

    #[test]
    fn endpoints_and_paths() {
        let a = access(&[]);
        let r = request(&a, "GET", "", "").unwrap();
        assert_eq!(r.url(), "https://s3.eu-west-1.amazonaws.com/");
        let r = request(&a, "GET", "logs", "2024/a b+c.txt").unwrap();
        assert_eq!(
            r.url(),
            "https://logs.s3.eu-west-1.amazonaws.com/2024/a%20b%2Bc.txt"
        );
        let r = request(&a, "GET", "site.example", "i.html").unwrap();
        assert_eq!(
            r.url(),
            "https://s3.eu-west-1.amazonaws.com/site.example/i.html"
        );
        let r = list_request(&a, "logs", "2024/", Some("/"), Some("tok=")).unwrap();
        assert_eq!(
            r.url(),
            "https://logs.s3.eu-west-1.amazonaws.com/?continuation-token=tok%3D&delimiter=%2F&list-type=2&max-keys=1000&prefix=2024%2F"
        );
        let m = access(&[("S3_ENDPOINT", "http://localhost:9000")]);
        let r = request(&m, "GET", "logs", "k").unwrap();
        assert_eq!(r.url(), "http://localhost:9000/logs/k");
        assert!(
            request(
                &Access {
                    env: CloudEnv::default(),
                    creds: None
                },
                "GET",
                "b",
                ""
            )
            .is_err()
        );
    }
}
