//! Which env key holds the service port, and what port to assume when
//! the env leaves it blank.

use crate::model::AppKind;

/// Keys tried in order before the regex fallback.
const PREFERRED: &[&str] = &[
    "PORT",
    "APP_PORT",
    "HTTP_PORT",
    "SERVER_PORT",
    "WEB_PORT",
    "API_PORT",
    "LISTEN_PORT",
    "LOCUST_WEB_PORT",
];

/// Prefixes that mark a *dependency's* port, never the app's own.
const NOT_OURS: &[&str] = &[
    "DB",
    "DATABASE",
    "PG",
    "POSTGRES",
    "MYSQL",
    "MONGO",
    "REDIS",
    "KAFKA",
    "RABBIT",
    "AMQP",
    "SMTP",
    "MAIL",
    "ELASTIC",
    "ES",
    "MEMCACHE",
    "VITE_",
    "NEXT_PUBLIC_",
    "REACT_APP_",
];

/// The key that holds this app's port, if the sample has one.
pub fn port_key_from_keys(keys: &[&str]) -> Option<String> {
    for p in PREFERRED {
        if keys.contains(p) {
            return Some((*p).to_string());
        }
    }
    keys.iter()
        .find(|k| {
            let upper = k.to_ascii_uppercase();
            // `PORT` as a word: `REPORT_SERVICE_URL`, `SUPPORT_EMAIL`,
            // `TRANSPORT` and `IMPORT_BUCKET` hold no port (a launch's
            // `local` would have put the app's port in their place).
            upper.split(['_', '-', '.']).any(|w| w == "PORT")
                && !NOT_OURS
                    .iter()
                    .any(|p| upper.starts_with(p) && !p.ends_with('_') || upper.starts_with(p))
        })
        .map(|k| k.to_string())
}

/// The conventional dev port per kind.
pub fn default_port(kind: AppKind) -> Option<u16> {
    Some(match kind {
        AppKind::Node => 3000,
        AppKind::Python => 8000,
        AppKind::Locust => 8089,
        AppKind::Rust => 8080,
        AppKind::Custom => return None,
    })
}

/// `--port 5173`, `--port=5173`, `-p 5173` in a script body.
pub fn port_from_script(script: &str) -> Option<u16> {
    let toks: Vec<&str> = script.split_whitespace().collect();
    for (i, t) in toks.iter().enumerate() {
        if let Some(v) = t.strip_prefix("--port=") {
            return v.parse().ok();
        }
        if (*t == "--port" || *t == "-p")
            && let Some(n) = toks.get(i + 1)
        {
            return n.parse().ok();
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_the_apps_port_not_a_dependencys() {
        assert_eq!(
            port_key_from_keys(&["DB_PORT", "PORT"]).as_deref(),
            Some("PORT")
        );
        assert_eq!(
            port_key_from_keys(&["DB_PORT", "APP_PORT"]).as_deref(),
            Some("APP_PORT")
        );
        assert_eq!(port_key_from_keys(&["POSTGRES_PORT", "REDIS_PORT"]), None);
        assert_eq!(
            port_key_from_keys(&["GATEWAY_PORT"]).as_deref(),
            Some("GATEWAY_PORT")
        );
        assert_eq!(port_key_from_keys(&["VITE_PORT"]), None, "client-side var");
        assert_eq!(port_key_from_keys(&[]), None);
    }

    #[test]
    fn port_is_a_word_not_part_of_one() {
        // A work-shaped env with no usual port name: the infra URL that
        // spells `PORT` inside a word is never the app's port key (local
        // derivation would have written the app's port over it).
        assert_eq!(
            port_key_from_keys(&["REPORT_SERVICE_URL", "SUPPORT_EMAIL", "SVC_PORT"]).as_deref(),
            Some("SVC_PORT")
        );
        assert_eq!(
            port_key_from_keys(&["TRANSPORT", "IMPORT_BUCKET", "PORTAL_URL"]),
            None
        );
        assert_eq!(
            port_key_from_keys(&["svc-port"]).as_deref(),
            Some("svc-port")
        );
    }

    #[test]
    fn script_ports() {
        assert_eq!(port_from_script("vite --port 5173"), Some(5173));
        assert_eq!(port_from_script("next dev -p 3001"), Some(3001));
        assert_eq!(port_from_script("serve --port=8080 dist"), Some(8080));
        assert_eq!(port_from_script("node x.js"), None);
    }
}
