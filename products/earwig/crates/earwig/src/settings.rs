//! `earwig config`: where the window's `config.toml` is, the values in
//! effect, and the lines that were ignored. Reads only.

use std::path::Path;

use earwig_core::config::{self, OPTIONS};

/// `earwig config` for the file at `path` (text or `--json`), or the
/// template with `template`.
pub fn out(path: &Path, template: bool, json: bool) -> String {
    if template {
        return config::template();
    }
    let exists = path.exists();
    let loaded = config::load(path);
    let values: Vec<(&str, String)> = OPTIONS
        .iter()
        .map(|o| (o.name, loaded.config.value_text(o.name).unwrap_or_default()))
        .collect();
    if json {
        let options: serde_json::Map<String, serde_json::Value> = values
            .iter()
            .map(|(n, v)| {
                let v = serde_json::from_str(v).unwrap_or(serde_json::Value::String(v.clone()));
                (n.to_string(), v)
            })
            .collect();
        let ignored: Vec<_> = loaded
            .problems
            .iter()
            .map(|p| serde_json::json!({"line": p.line, "text": p.text, "why": p.why}))
            .collect();
        return serde_json::json!({
            "path": path.display().to_string(),
            "exists": exists,
            "options": options,
            "ignored": ignored,
        })
        .to_string()
            + "\n";
    }
    let mut s = format!(
        "{}{}\n",
        path.display(),
        if exists {
            ""
        } else {
            " (not written yet: the window writes it at its first start; every option is at its default)"
        }
    );
    let w = OPTIONS.iter().map(|o| o.name.len()).max().unwrap_or(0);
    for (o, (n, v)) in OPTIONS.iter().zip(&values) {
        let mark = if *v == o.default { "" } else { "  (changed)" };
        s.push_str(&format!("  {n:<w$} = {v}{mark}\n"));
    }
    if let Some(m) = loaded.message() {
        s.push_str(&m);
        s.push('\n');
        for p in loaded.problems.iter().take(20) {
            s.push_str(&format!("  line {}: {} ({})\n", p.line, p.text, p.why));
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_prints_values_and_the_ignored_lines() {
        let dir = std::env::temp_dir().join(format!("earwig-config-cmd-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("config.toml");
        let none = out(&p, false, false);
        assert!(none.contains("not written yet"), "{none}");
        assert!(
            none.contains("  theme                  = \"system\"\n"),
            "{none}"
        );
        std::fs::write(&p, "theme = \"dark\"\npoll_interval_ms = fast\n").unwrap();
        let text = out(&p, false, false);
        assert!(
            text.contains("theme                  = \"dark\"  (changed)"),
            "{text}"
        );
        assert!(text.contains("config.toml line 2 ignored"), "{text}");
        assert!(text.contains("  line 2: poll_interval_ms = fast"), "{text}");
        let json: serde_json::Value = serde_json::from_str(&out(&p, false, true)).unwrap();
        assert_eq!(json["options"]["theme"], "dark");
        assert_eq!(json["options"]["poll_interval_ms"], 500);
        assert_eq!(json["ignored"][0]["line"], 2);
        assert_eq!(out(&p, true, false), config::template());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
