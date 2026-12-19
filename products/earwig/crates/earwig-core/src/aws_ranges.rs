//! AWS's published IP ranges, as a fallback for naming a remote address
//! when no hostname says what it is.
//!
//! A compact snapshot of <https://ip-ranges.amazonaws.com/ip-ranges.json>
//! is embedded at build time (`data/aws-ip-ranges.txt`); earwig never
//! fetches it at runtime. To refresh the snapshot:
//!
//! ```sh
//! curl -sSfo /tmp/ip-ranges.json https://ip-ranges.amazonaws.com/ip-ranges.json
//! cargo run -p earwig-core --example aws_ranges -- /tmp/ip-ranges.json \
//!     > crates/earwig-core/data/aws-ip-ranges.txt
//! ```
//!
//! File format: `#` comments, `@SERVICE region` lines starting a group,
//! then one CIDR prefix per line. Each prefix appears once, under its
//! most specific service (`S3` over `EC2` over `AMAZON`).

use std::collections::BTreeMap;
use std::net::IpAddr;

use crate::model::{Service, ServiceCategory};

const EMBEDDED: &str = include_str!("../data/aws-ip-ranges.txt");

/// Longest-prefix lookup over AWS's IP ranges.
pub struct AwsRanges {
    /// (prefix length, sorted (network, label index)), longest first.
    v4: Vec<(u8, Vec<(u32, u16)>)>,
    v6: Vec<(u8, Vec<(u128, u16)>)>,
    labels: Vec<(String, String)>,
    /// The snapshot's `createDate`, when the file names one.
    pub created: Option<String>,
}

impl std::fmt::Debug for AwsRanges {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AwsRanges")
            .field("prefixes", &self.len())
            .field("created", &self.created)
            .finish()
    }
}

fn mask4(len: u8) -> u32 {
    if len == 0 {
        0
    } else {
        u32::MAX << (32 - u32::from(len))
    }
}

fn mask6(len: u8) -> u128 {
    if len == 0 {
        0
    } else {
        u128::MAX << (128 - u32::from(len))
    }
}

impl AwsRanges {
    /// The snapshot built into this binary.
    pub fn embedded() -> AwsRanges {
        AwsRanges::parse(EMBEDDED)
    }

    /// Parse the compact format. Lines that do not parse are skipped.
    pub fn parse(text: &str) -> AwsRanges {
        let mut labels: Vec<(String, String)> = Vec::new();
        let mut v4: BTreeMap<u8, Vec<(u32, u16)>> = BTreeMap::new();
        let mut v6: BTreeMap<u8, Vec<(u128, u16)>> = BTreeMap::new();
        let mut created = None;
        let mut current: Option<u16> = None;
        for line in text.lines() {
            let line = line.trim();
            if let Some(c) = line.strip_prefix('#') {
                if let Some(d) = c.split("createDate:").nth(1) {
                    created = d.split_whitespace().next().map(str::to_string);
                }
                continue;
            }
            if let Some(g) = line.strip_prefix('@') {
                let mut it = g.split_whitespace();
                let (Some(svc), Some(region)) = (it.next(), it.next()) else {
                    current = None;
                    continue;
                };
                if labels.len() >= usize::from(u16::MAX) {
                    current = None;
                    continue;
                }
                labels.push((svc.to_string(), region.to_string()));
                current = Some((labels.len() - 1) as u16);
                continue;
            }
            let (Some(label), Some((addr, len))) = (current, line.split_once('/')) else {
                continue;
            };
            let Ok(len) = len.parse::<u8>() else { continue };
            match addr.parse::<IpAddr>() {
                Ok(IpAddr::V4(a)) if len <= 32 => {
                    v4.entry(len)
                        .or_default()
                        .push((u32::from(a) & mask4(len), label));
                }
                Ok(IpAddr::V6(a)) if len <= 128 => {
                    v6.entry(len)
                        .or_default()
                        .push((u128::from(a) & mask6(len), label));
                }
                _ => {}
            }
        }
        let v4 = v4
            .into_iter()
            .rev()
            .map(|(l, mut v)| {
                v.sort_unstable();
                v.dedup_by_key(|e| e.0);
                (l, v)
            })
            .collect();
        let v6 = v6
            .into_iter()
            .rev()
            .map(|(l, mut v)| {
                v.sort_unstable();
                v.dedup_by_key(|e| e.0);
                (l, v)
            })
            .collect();
        AwsRanges {
            v4,
            v6,
            labels,
            created,
        }
    }

    /// Number of prefixes.
    pub fn len(&self) -> usize {
        self.v4.iter().map(|(_, v)| v.len()).sum::<usize>()
            + self.v6.iter().map(|(_, v)| v.len()).sum::<usize>()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// AWS's service key (`S3`, `EC2`, `AMAZON`, ...) and region
    /// (`us-east-1`, `GLOBAL`) of the most specific range containing `ip`.
    pub fn lookup(&self, ip: IpAddr) -> Option<(&str, &str)> {
        let ip = match ip {
            IpAddr::V6(v6) => v6.to_ipv4_mapped().map(IpAddr::V4).unwrap_or(ip),
            v4 => v4,
        };
        let label = match ip {
            IpAddr::V4(a) => {
                let a = u32::from(a);
                self.v4.iter().find_map(|(len, v)| {
                    let net = a & mask4(*len);
                    v.binary_search_by_key(&net, |e| e.0).ok().map(|i| v[i].1)
                })
            }
            IpAddr::V6(a) => {
                let a = u128::from(a);
                self.v6.iter().find_map(|(len, v)| {
                    let net = a & mask6(*len);
                    v.binary_search_by_key(&net, |e| e.0).ok().map(|i| v[i].1)
                })
            }
        }?;
        self.labels
            .get(usize::from(label))
            .map(|(s, r)| (s.as_str(), r.as_str()))
    }

    /// The AWS service an address belongs to, as a [`Service`]
    /// ("AWS S3 (us-east-1)").
    pub fn service(&self, ip: IpAddr) -> Option<Service> {
        let (svc, region) = self.lookup(ip)?;
        let name = service_name(svc);
        Some(Service {
            name: if name.is_empty() {
                "AWS".to_string()
            } else {
                format!("AWS {name}")
            },
            category: ServiceCategory::Aws,
            region: (!region.eq_ignore_ascii_case("GLOBAL")).then(|| region.to_string()),
        })
    }
}

/// Display name for an ip-ranges.json service key; empty for `AMAZON`.
fn service_name(key: &str) -> String {
    match key {
        "AMAZON" => String::new(),
        "EC2" => "EC2".into(),
        "S3" => "S3".into(),
        "DYNAMODB" => "DynamoDB".into(),
        "CLOUDFRONT" | "CLOUDFRONT_ORIGIN_FACING" => "CloudFront".into(),
        "API_GATEWAY" => "API Gateway".into(),
        "GLOBALACCELERATOR" => "Global Accelerator".into(),
        "EBS" => "EBS".into(),
        "EFS" => "EFS".into(),
        "CODEBUILD" => "CodeBuild".into(),
        "CLOUD9" => "Cloud9".into(),
        "AURORA_DSQL" => "Aurora DSQL".into(),
        "EC2_INSTANCE_CONNECT" => "EC2 Instance Connect".into(),
        "KINESIS_VIDEO_STREAMS" => "Kinesis Video Streams".into(),
        "WORKSPACES_GATEWAYS" => "WorkSpaces".into(),
        "AMAZON_CONNECT" => "Connect".into(),
        "AMAZON_APPFLOW" => "AppFlow".into(),
        "MEDIA_PACKAGE_V2" => "MediaPackage".into(),
        k if k.starts_with("ROUTE53") => "Route 53".into(),
        k if k.starts_with("CHIME") => "Chime".into(),
        k if k.starts_with("IVS") => "IVS".into(),
        other => other.replace('_', " "),
    }
}

/// How specific a service key is: lower wins.
fn rank(svc: &str) -> u8 {
    match svc {
        "AMAZON" => 2,
        "EC2" => 1,
        _ => 0,
    }
}

/// Turn AWS's `ip-ranges.json` into the compact embedded format.
pub fn compact_from_json(json: &str) -> Result<String, String> {
    let v: serde_json::Value = serde_json::from_str(json).map_err(|e| e.to_string())?;
    let mut best: BTreeMap<String, (String, String)> = BTreeMap::new();
    let mut consider = |prefix: &str, svc: &str, region: &str| {
        let e = best
            .entry(prefix.to_string())
            .or_insert_with(|| (svc.to_string(), region.to_string()));
        if (rank(svc), svc) < (rank(&e.0), e.0.as_str()) {
            *e = (svc.to_string(), region.to_string());
        }
    };
    for (list, key) in [("prefixes", "ip_prefix"), ("ipv6_prefixes", "ipv6_prefix")] {
        let Some(items) = v.get(list).and_then(|x| x.as_array()) else {
            return Err(format!("no `{list}` array"));
        };
        for p in items {
            let (Some(prefix), Some(svc), Some(region)) = (
                p.get(key).and_then(|x| x.as_str()),
                p.get("service").and_then(|x| x.as_str()),
                p.get("region").and_then(|x| x.as_str()),
            ) else {
                continue;
            };
            consider(prefix, svc, region);
        }
    }
    let mut groups: BTreeMap<(String, String), Vec<String>> = BTreeMap::new();
    for (prefix, label) in best {
        groups.entry(label).or_default().push(prefix);
    }
    let mut out = String::new();
    out.push_str("# AWS IP address ranges, compacted for earwig (one prefix per line,\n");
    out.push_str("# under its most specific service). Source:\n");
    out.push_str("# https://ip-ranges.amazonaws.com/ip-ranges.json\n");
    out.push_str(&format!(
        "# syncToken: {} createDate: {}\n",
        v.get("syncToken").and_then(|x| x.as_str()).unwrap_or("?"),
        v.get("createDate").and_then(|x| x.as_str()).unwrap_or("?"),
    ));
    out.push_str("# Refresh: see crates/earwig-core/src/aws_ranges.rs\n");
    for ((svc, region), prefixes) in groups {
        out.push_str(&format!("@{svc} {region}\n"));
        for p in prefixes {
            out.push_str(&p);
            out.push('\n');
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"{
      "syncToken": "1", "createDate": "2026-01-01-00-00-00",
      "prefixes": [
        {"ip_prefix": "52.216.0.0/15", "region": "us-east-1", "service": "AMAZON"},
        {"ip_prefix": "52.216.0.0/15", "region": "us-east-1", "service": "S3"},
        {"ip_prefix": "52.216.0.0/15", "region": "us-east-1", "service": "EC2"},
        {"ip_prefix": "52.0.0.0/11", "region": "us-east-1", "service": "AMAZON"},
        {"ip_prefix": "13.32.0.0/15", "region": "GLOBAL", "service": "CLOUDFRONT"},
        {"ip_prefix": "bogus", "region": "x", "service": "EC2"}
      ],
      "ipv6_prefixes": [
        {"ipv6_prefix": "2600:1f18::/33", "region": "us-east-1", "service": "EC2"}
      ]
    }"#;

    #[test]
    fn compacts_and_looks_up_longest_prefix() {
        let text = compact_from_json(SAMPLE).unwrap();
        assert!(text.contains("@S3 us-east-1\n52.216.0.0/15\n"), "{text}");
        assert!(!text.contains("@EC2 us-east-1\n52.216.0.0/15"));
        let r = AwsRanges::parse(&text);
        assert_eq!(r.created.as_deref(), Some("2026-01-01-00-00-00"));
        let s = r.service("52.217.10.1".parse().unwrap()).unwrap();
        assert_eq!(s.label(), "AWS S3 (us-east-1)");
        let s = r.service("52.1.2.3".parse().unwrap()).unwrap();
        assert_eq!(s.label(), "AWS (us-east-1)");
        let s = r.service("13.33.0.9".parse().unwrap()).unwrap();
        assert_eq!(s.label(), "AWS CloudFront");
        let s = r.service("2600:1f18:4000::1".parse().unwrap()).unwrap();
        assert_eq!(s.label(), "AWS EC2 (us-east-1)");
        // v4-mapped v6
        assert!(r.service("::ffff:52.217.10.1".parse().unwrap()).is_some());
        assert!(r.service("8.8.8.8".parse().unwrap()).is_none());
        assert!(r.service("2001:db8::1".parse().unwrap()).is_none());
    }

    #[test]
    fn embedded_snapshot_is_loaded() {
        let r = AwsRanges::embedded();
        assert!(r.len() > 5_000, "{r:?}");
        assert!(r.created.is_some());
        // Inside AWS ranges (us-east-1 is the biggest region).
        assert!(r.service("52.94.0.1".parse().unwrap()).is_some());
        // Not AWS.
        for ip in ["8.8.8.8", "1.1.1.1", "127.0.0.1", "192.168.1.1", "::1"] {
            assert!(r.service(ip.parse().unwrap()).is_none(), "{ip}");
        }
    }

    #[test]
    fn malformed_files_are_skipped_line_by_line() {
        let r = AwsRanges::parse("@S3\n1.2.3.0/24\n@S3 r\n1.2.3.0/99\nzzz/8\n1.2.3.0/24\n/\n@\n");
        assert_eq!(r.len(), 1);
        assert!(compact_from_json("{}").is_err());
        assert!(compact_from_json("not json").is_err());
    }
}
