//! Name what is on the other end of a connection: AWS services (with
//! region) from `*.amazonaws.com` hostnames, other well-known cloud APIs by
//! hostname suffix, AWS's published IP ranges, and well-known ports.

use std::net::IpAddr;

use crate::aws_ranges::AwsRanges;
use crate::model::{Protocol, Service, ServiceCategory};

/// Classify a remote endpoint. The hostname wins over the port: an RDS
/// endpoint on 5432 is "AWS RDS", not "Postgres".
pub fn classify(host: Option<&str>, port: u16, protocol: Protocol) -> Option<Service> {
    if let Some(h) = host {
        if let Some(s) = aws_service(h) {
            return Some(s);
        }
        if let Some(s) = host_service(h) {
            return Some(s);
        }
    }
    port_service(port, protocol)
}

/// Classify with every clue: the hostname first; then a specific port
/// (Postgres on 5432 says more than "AWS EC2"); then AWS's IP ranges
/// (an S3 address on 443 is "AWS S3", not just "HTTPS"); then generic
/// web ports.
pub fn classify_addr(
    host: Option<&str>,
    ip: IpAddr,
    port: u16,
    protocol: Protocol,
    ranges: Option<&AwsRanges>,
) -> Option<Service> {
    if let Some(h) = host
        && let Some(s) = aws_service(h).or_else(|| host_service(h))
    {
        return Some(s);
    }
    let by_port = port_service(port, protocol);
    if let Some(p) = &by_port
        && p.category != ServiceCategory::Web
    {
        return by_port;
    }
    if let Some(s) = ranges.and_then(|r| r.service(ip)) {
        return Some(s);
    }
    by_port
}

/// AWS service and region from an AWS hostname:
/// `s3.us-west-2.amazonaws.com`, `my-bucket.s3.amazonaws.com`,
/// `sts.amazonaws.com`, `mydb.abc.eu-west-1.rds.amazonaws.com`,
/// `s3-us-west-2-r-w.amazonaws.com`, `ec2-1-2-3-4.compute-1.amazonaws.com`,
/// `d111.cloudfront.net`.
pub fn aws_service(host: &str) -> Option<Service> {
    let h = host.trim_end_matches('.').to_ascii_lowercase();
    if h.ends_with(".cloudfront.net") {
        return Some(aws("CloudFront", None));
    }
    if h.ends_with(".amazoncognito.com") {
        return Some(aws("Cognito", region_in(&h)));
    }
    let rest = h
        .strip_suffix(".amazonaws.com")
        .or_else(|| h.strip_suffix(".amazonaws.com.cn"))?;
    let labels: Vec<&str> = rest.split('.').collect();

    let mut service: Option<&'static str> = None;
    let mut region: Option<String> = None;
    // Nearest the domain first: in `bucket.s3.us-east-1` the service is
    // `s3`, not whatever the bucket happens to be called.
    for label in labels.iter().rev() {
        if region.is_none() {
            region = region_in(label);
        }
        if service.is_none() {
            service = aws_label(label);
            if service == Some("EC2") && region.is_none() && label.starts_with("compute-1") {
                region = Some("us-east-1".into());
            }
        }
    }
    Some(aws(service.unwrap_or("AWS"), region))
}

fn aws(name: &str, region: Option<String>) -> Service {
    let name = if name == "AWS" {
        name.to_string()
    } else {
        format!("AWS {name}")
    };
    Service {
        name,
        category: ServiceCategory::Aws,
        region,
    }
}

/// The service name for one hostname label or signing name
/// (`bedrock-runtime` → `Bedrock Runtime`, `dynamodb` → `DynamoDB`).
pub fn aws_label_name(label: &str) -> Option<&'static str> {
    aws_label(label)
}

/// Map one hostname label to an AWS service name.
fn aws_label(label: &str) -> Option<&'static str> {
    let l = label.strip_suffix("-fips").unwrap_or(label);
    // Legacy and reverse-DNS forms: `s3-us-west-2`, `s3-external-1`,
    // `s3-w`, `s3-1-w`.
    if l == "s3" || l.starts_with("s3-") {
        return Some(match l {
            "s3-control" => "S3 Control",
            "s3-accesspoint" => "S3 Access Point",
            _ => "S3",
        });
    }
    if l.starts_with("compute") || l.starts_with("ec2-") {
        return Some("EC2");
    }
    Some(match l {
        "sts" => "STS",
        "sqs" | "queue" => "SQS",
        "sns" => "SNS",
        "dynamodb" => "DynamoDB",
        "lambda" => "Lambda",
        "ec2" => "EC2",
        "kms" => "KMS",
        "secretsmanager" => "Secrets Manager",
        "ssm" => "SSM",
        "logs" => "CloudWatch Logs",
        "monitoring" => "CloudWatch",
        "events" => "EventBridge",
        "kinesis" => "Kinesis",
        "firehose" => "Firehose",
        "ecr" => "ECR",
        "ecs" => "ECS",
        "eks" => "EKS",
        "rds" => "RDS",
        "rds-data" => "RDS Data API",
        "cache" | "elasticache" => "ElastiCache",
        "elb" | "elasticloadbalancing" => "ELB",
        "execute-api" | "apigateway" => "API Gateway",
        "cognito-idp" | "cognito-identity" => "Cognito",
        "iam" => "IAM",
        "route53" => "Route 53",
        "cloudformation" => "CloudFormation",
        "states" => "Step Functions",
        "athena" => "Athena",
        "glue" => "Glue",
        "es" | "aoss" => "OpenSearch",
        "bedrock" => "Bedrock",
        "bedrock-runtime" => "Bedrock Runtime",
        "bedrock-agent-runtime" => "Bedrock Agent Runtime",
        "bedrock-agent" => "Bedrock Agent",
        "bedrock-agentcore" => "Bedrock AgentCore",
        "bedrock-agentcore-control" => "Bedrock AgentCore Control",
        "bedrock-data-automation" => "Bedrock Data Automation",
        "bedrock-data-automation-runtime" => "Bedrock Data Automation Runtime",
        "ssmmessages" => "SSM Messages",
        "ec2messages" => "EC2 Messages",
        "servicequotas" => "Service Quotas",
        "cloudtrail" => "CloudTrail",
        "sagemaker" => "SageMaker",
        "email" | "ses" | "email-smtp" => "SES",
        "xray" => "X-Ray",
        "appsync-api" | "appsync" => "AppSync",
        "redshift" | "redshift-data" => "Redshift",
        "kafka" => "MSK",
        "mq" => "Amazon MQ",
        "codeartifact" => "CodeArtifact",
        "acm" => "ACM",
        "organizations" => "Organizations",
        "sso" | "oidc" => "IAM Identity Center",
        "lambda-url" => "Lambda URL",
        _ => return None,
    })
}

/// Find an AWS region name (`us-east-1`, `eu-central-2`, `us-gov-west-1`,
/// `cn-north-1`) inside a hostname label.
fn region_in(label: &str) -> Option<String> {
    let parts: Vec<&str> = label.split(['-', '.']).collect();
    const GEOS: [&str; 9] = ["us", "eu", "ap", "sa", "ca", "me", "af", "il", "cn"];
    const DIRS: [&str; 9] = [
        "east",
        "west",
        "north",
        "south",
        "central",
        "northeast",
        "southeast",
        "northwest",
        "southwest",
    ];
    for i in 0..parts.len() {
        if !GEOS.contains(&parts[i]) {
            continue;
        }
        let mut j = i + 1;
        let mut name = vec![parts[i]];
        if parts.get(j) == Some(&"gov") || parts.get(j) == Some(&"iso") {
            name.push(parts[j]);
            j += 1;
        }
        let (Some(dir), Some(num)) = (parts.get(j), parts.get(j + 1)) else {
            continue;
        };
        if DIRS.contains(dir) && !num.is_empty() && num.chars().all(|c| c.is_ascii_digit()) {
            name.push(dir);
            name.push(num);
            return Some(name.join("-"));
        }
    }
    None
}

/// Well-known non-AWS hosts by suffix.
fn host_service(host: &str) -> Option<Service> {
    let h = host.trim_end_matches('.').to_ascii_lowercase();
    const TABLE: &[(&str, &str, ServiceCategory)] = &[
        ("storage.googleapis.com", "GCS", ServiceCategory::Cloud),
        ("googleapis.com", "Google Cloud", ServiceCategory::Cloud),
        (
            "blob.core.windows.net",
            "Azure Blob",
            ServiceCategory::Cloud,
        ),
        (
            "database.windows.net",
            "Azure SQL",
            ServiceCategory::Database,
        ),
        (
            "servicebus.windows.net",
            "Azure Service Bus",
            ServiceCategory::Queue,
        ),
        ("windows.net", "Azure", ServiceCategory::Cloud),
        ("azure.com", "Azure", ServiceCategory::Cloud),
        ("mongodb.net", "MongoDB Atlas", ServiceCategory::Database),
        (
            "snowflakecomputing.com",
            "Snowflake",
            ServiceCategory::Database,
        ),
        ("supabase.co", "Supabase", ServiceCategory::Database),
        ("upstash.io", "Upstash", ServiceCategory::Cache),
        ("confluent.cloud", "Confluent Kafka", ServiceCategory::Queue),
        ("datadoghq.com", "Datadog", ServiceCategory::Observability),
        ("datadoghq.eu", "Datadog", ServiceCategory::Observability),
        ("sentry.io", "Sentry", ServiceCategory::Observability),
        ("newrelic.com", "New Relic", ServiceCategory::Observability),
        ("honeycomb.io", "Honeycomb", ServiceCategory::Observability),
        (
            "grafana.net",
            "Grafana Cloud",
            ServiceCategory::Observability,
        ),
        ("api.openai.com", "OpenAI API", ServiceCategory::Web),
        ("api.anthropic.com", "Anthropic API", ServiceCategory::Web),
        ("api.stripe.com", "Stripe API", ServiceCategory::Web),
        ("api.github.com", "GitHub API", ServiceCategory::Web),
        ("githubusercontent.com", "GitHub", ServiceCategory::Web),
        ("github.com", "GitHub", ServiceCategory::Web),
        ("cloudflare.com", "Cloudflare", ServiceCategory::Infra),
        ("1e100.net", "Google", ServiceCategory::Cloud),
    ];
    TABLE
        .iter()
        .find(|(suffix, _, _)| h == *suffix || h.ends_with(&format!(".{suffix}")))
        .map(|(_, name, category)| Service {
            name: (*name).to_string(),
            category: *category,
            region: None,
        })
}

/// Well-known ports.
pub fn port_service(port: u16, protocol: Protocol) -> Option<Service> {
    use ServiceCategory::*;
    let (name, category) = match (port, protocol) {
        (443, Protocol::Udp) => ("HTTPS (QUIC)", Web),
        (53, _) => ("DNS", Infra),
        (5353, Protocol::Udp) => ("mDNS", Infra),
        (123, Protocol::Udp) => ("NTP", Infra),
        (_, Protocol::Udp) => return None,
        (80 | 8080 | 8000 | 3000, _) => ("HTTP", Web),
        (443 | 8443, _) => ("HTTPS", Web),
        (22, _) => ("SSH", Infra),
        (25 | 465 | 587, _) => ("SMTP", Web),
        (5432, _) => ("Postgres", Database),
        (3306, _) => ("MySQL", Database),
        (1433, _) => ("SQL Server", Database),
        (1521, _) => ("Oracle", Database),
        (27017..=27019, _) => ("MongoDB", Database),
        (9042, _) => ("Cassandra", Database),
        (26257, _) => ("CockroachDB", Database),
        (8123 | 9000, _) => ("ClickHouse", Database),
        (6379 | 6380, _) => ("Redis", Cache),
        (11211, _) => ("Memcached", Cache),
        (9092..=9094, _) => ("Kafka", Queue),
        (5672 | 5671, _) => ("RabbitMQ", Queue),
        (4222, _) => ("NATS", Queue),
        (7233, _) => ("Temporal", Queue),
        (9200 | 9300, _) => ("Elasticsearch", Search),
        (2181, _) => ("ZooKeeper", Infra),
        (2379 | 2380, _) => ("etcd", Infra),
        (8500, _) => ("Consul", Infra),
        (4317, _) => ("OTLP gRPC", Observability),
        (4318, _) => ("OTLP HTTP", Observability),
        (9411, _) => ("Zipkin", Observability),
        (8125, _) => ("StatsD", Observability),
        _ => return None,
    };
    Some(Service {
        name: name.to_string(),
        category,
        region: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn aws_pair(h: &str) -> (String, Option<String>) {
        let s = aws_service(h).unwrap_or_else(|| panic!("no AWS match for {h}"));
        assert_eq!(s.category, ServiceCategory::Aws);
        (s.name, s.region)
    }

    #[test]
    fn aws_hostnames() {
        let cases: &[(&str, &str, Option<&str>)] = &[
            ("s3.us-west-2.amazonaws.com", "AWS S3", Some("us-west-2")),
            ("my-bucket.s3.amazonaws.com", "AWS S3", None),
            (
                "my-bucket.s3.eu-central-1.amazonaws.com",
                "AWS S3",
                Some("eu-central-1"),
            ),
            (
                "s3.dualstack.ap-southeast-2.amazonaws.com",
                "AWS S3",
                Some("ap-southeast-2"),
            ),
            (
                "s3-us-west-2-r-w.amazonaws.com",
                "AWS S3",
                Some("us-west-2"),
            ),
            ("s3-external-1.amazonaws.com", "AWS S3", None),
            ("sts.amazonaws.com", "AWS STS", None),
            ("sts.us-east-2.amazonaws.com", "AWS STS", Some("us-east-2")),
            (
                "sts-fips.us-east-1.amazonaws.com",
                "AWS STS",
                Some("us-east-1"),
            ),
            (
                "dynamodb.us-east-1.amazonaws.com",
                "AWS DynamoDB",
                Some("us-east-1"),
            ),
            ("sqs.eu-west-1.amazonaws.com", "AWS SQS", Some("eu-west-1")),
            (
                "lambda.ap-south-1.amazonaws.com",
                "AWS Lambda",
                Some("ap-south-1"),
            ),
            (
                "api.ecr.us-east-1.amazonaws.com",
                "AWS ECR",
                Some("us-east-1"),
            ),
            (
                "secretsmanager.us-gov-west-1.amazonaws.com",
                "AWS Secrets Manager",
                Some("us-gov-west-1"),
            ),
            (
                "mydb.c9akciq32.us-east-1.rds.amazonaws.com",
                "AWS RDS",
                Some("us-east-1"),
            ),
            (
                "abc123.execute-api.eu-west-2.amazonaws.com",
                "AWS API Gateway",
                Some("eu-west-2"),
            ),
            (
                "my-lb-1234.us-west-1.elb.amazonaws.com",
                "AWS ELB",
                Some("us-west-1"),
            ),
            (
                "ec2-54-1-2-3.compute-1.amazonaws.com",
                "AWS EC2",
                Some("us-east-1"),
            ),
            (
                "ec2-54-1-2-3.us-west-2.compute.amazonaws.com",
                "AWS EC2",
                Some("us-west-2"),
            ),
            (
                "bedrock-runtime.us-east-1.amazonaws.com",
                "AWS Bedrock Runtime",
                Some("us-east-1"),
            ),
            (
                "logs.ca-central-1.amazonaws.com",
                "AWS CloudWatch Logs",
                Some("ca-central-1"),
            ),
            (
                "kms.cn-north-1.amazonaws.com.cn",
                "AWS KMS",
                Some("cn-north-1"),
            ),
            (
                "something-new.us-east-1.amazonaws.com",
                "AWS",
                Some("us-east-1"),
            ),
            ("d111111abcdef8.cloudfront.net", "AWS CloudFront", None),
            ("S3.US-WEST-2.AMAZONAWS.COM.", "AWS S3", Some("us-west-2")),
        ];
        for (host, name, region) in cases {
            let (n, r) = aws_pair(host);
            assert_eq!(n, *name, "{host}");
            assert_eq!(r.as_deref(), *region, "{host}");
        }
    }

    #[test]
    fn non_aws_hosts_are_not_aws() {
        for h in [
            "example.com",
            "amazonaws.com.evil.net",
            "notamazonaws.com",
            "localhost",
        ] {
            assert!(aws_service(h).is_none(), "{h}");
        }
    }

    #[test]
    fn well_known_ports() {
        let cases: &[(u16, Protocol, Option<&str>)] = &[
            (5432, Protocol::Tcp, Some("Postgres")),
            (6379, Protocol::Tcp, Some("Redis")),
            (3306, Protocol::Tcp, Some("MySQL")),
            (27017, Protocol::Tcp, Some("MongoDB")),
            (9092, Protocol::Tcp, Some("Kafka")),
            (443, Protocol::Tcp, Some("HTTPS")),
            (443, Protocol::Udp, Some("HTTPS (QUIC)")),
            (53, Protocol::Udp, Some("DNS")),
            (5432, Protocol::Udp, None),
            (12345, Protocol::Tcp, None),
        ];
        for (port, proto, want) in cases {
            let got = port_service(*port, *proto).map(|s| s.name);
            assert_eq!(got.as_deref(), *want, "{port}/{proto:?}");
        }
    }

    #[test]
    fn host_beats_port() {
        let s = classify(
            Some("mydb.abc.us-east-1.rds.amazonaws.com"),
            5432,
            Protocol::Tcp,
        )
        .unwrap();
        assert_eq!(s.label(), "AWS RDS (us-east-1)");
        let s = classify(Some("cluster0.abcd.mongodb.net"), 27017, Protocol::Tcp).unwrap();
        assert_eq!(s.name, "MongoDB Atlas");
        let s = classify(Some("unknown.example"), 6379, Protocol::Tcp).unwrap();
        assert_eq!(s.name, "Redis");
        assert!(classify(None, 40000, Protocol::Tcp).is_none());
    }

    #[test]
    fn aws_ip_ranges_are_a_fallback() {
        let r = AwsRanges::parse("@S3 us-east-1\n52.216.0.0/15\n@EC2 us-east-1\n3.80.0.0/12\n");
        let s3: IpAddr = "52.217.1.1".parse().unwrap();
        let ec2: IpAddr = "3.81.0.1".parse().unwrap();
        let c = |h: Option<&str>, ip, port| {
            classify_addr(h, ip, port, Protocol::Tcp, Some(&r)).map(|s| s.label())
        };
        // No hostname: the range names it, over a generic web port.
        assert_eq!(c(None, s3, 443).as_deref(), Some("AWS S3 (us-east-1)"));
        // A hostname wins.
        assert_eq!(
            c(Some("api.github.com"), s3, 443).as_deref(),
            Some("GitHub API")
        );
        // A specific port wins over a range.
        assert_eq!(c(None, ec2, 5432).as_deref(), Some("Postgres"));
        // A non-AWS hostname that says nothing still falls back to the range.
        assert_eq!(
            c(Some("app.example.com"), ec2, 443).as_deref(),
            Some("AWS EC2 (us-east-1)")
        );
        assert_eq!(
            c(None, "8.8.8.8".parse().unwrap(), 443).as_deref(),
            Some("HTTPS")
        );
        assert_eq!(
            classify_addr(None, s3, 443, Protocol::Tcp, None).map(|s| s.name),
            Some("HTTPS".into())
        );
    }
}
