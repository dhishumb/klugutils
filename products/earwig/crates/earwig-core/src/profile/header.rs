//! The header every macOS memory/sampling tool prints:
//!
//! ```text
//! Process:         profile_target [81189]
//! Path:            /Users/USER/*/profile_target
//! ...
//! Physical footprint:         32.2M
//! Physical footprint (peak):  32.2M
//! ----
//! ```

use super::tree::parse_size;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReportHeader {
    pub process: Option<String>,
    pub pid: Option<u32>,
    pub path: Option<String>,
    pub footprint: Option<u64>,
    pub footprint_peak: Option<u64>,
}

impl ReportHeader {
    /// Read the fields that are present; missing ones stay `None`.
    pub fn parse(text: &str) -> ReportHeader {
        let mut h = ReportHeader::default();
        for line in text.lines().take(60) {
            let Some((key, value)) = line.split_once(':') else {
                continue;
            };
            let value = value.trim();
            match key.trim() {
                "Process" if h.process.is_none() => {
                    // `name [pid]`
                    match value.rsplit_once(" [") {
                        Some((name, pid)) => {
                            h.process = Some(name.trim().to_string());
                            h.pid = pid.trim_end_matches(']').trim().parse().ok();
                        }
                        None => h.process = Some(value.to_string()),
                    }
                }
                "Path" if h.path.is_none() => h.path = Some(value.to_string()),
                "Physical footprint" => h.footprint = parse_size(value),
                "Physical footprint (peak)" => h.footprint_peak = parse_size(value),
                _ => {}
            }
            if line.starts_with("----") {
                break;
            }
        }
        h
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_header() {
        let h = ReportHeader::parse(include_str!(
            "../../tests/fixtures/profile/vmmap_summary.txt"
        ));
        assert_eq!(h.process.as_deref(), Some("profile_target"));
        assert_eq!(h.pid, Some(81189));
        assert_eq!(h.footprint, parse_size("32.2M"));
        assert_eq!(h.footprint_peak, parse_size("32.2M"));
        assert_eq!(
            ReportHeader::parse("garbage\nProcess: [\n"),
            ReportHeader {
                process: Some("[".into()),
                ..Default::default()
            }
        );
    }
}
