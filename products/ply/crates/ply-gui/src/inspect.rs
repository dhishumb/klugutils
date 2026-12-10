// `ply inspect` / the palette's `inspect`: a pane's terminal state from
// plyd's term and each window's replica, laid out side by side with every
// difference flagged. The lines come from `Term::inspect` (ply-term); this
// only arranges them. What it prints holds the cursor row and the prompt
// row and nothing else of the screen, so it is not logged anywhere: the
// CLI prints it, the palette puts it on the clipboard.

use ply_protocol::PaneStateReport;

/// The report as text, and how many lines differ between plyd and a
/// window (names starting with `~` are expected to differ and don't
/// count).
pub fn format_report(r: &PaneStateReport) -> (String, usize) {
    let mut out = String::new();
    let windows = match r.windows {
        0 => "no window is attached".to_string(),
        1 => "1 window attached".to_string(),
        n => format!("{n} windows attached"),
    };
    out.push_str(&format!(
        "ply inspect: pane {} in session {:?} ({windows}, {} answered)\n",
        r.pane.0,
        r.session,
        r.replicas.len()
    ));
    let width = r
        .daemon
        .iter()
        .map(|(k, _)| k.trim_start_matches('~').chars().count())
        .max()
        .unwrap_or(0);
    let mut diffs = 0;
    for (key, value) in &r.daemon {
        let name = key.trim_start_matches('~');
        let mut differing: Vec<(u32, Option<&String>)> = Vec::new();
        if !key.starts_with('~') {
            for rep in r.replicas.iter().filter(|rep| !rep.lines.is_empty()) {
                let theirs = rep.lines.iter().find(|(k, _)| k == key).map(|(_, v)| v);
                if theirs != Some(value) {
                    differing.push((rep.window, theirs));
                }
            }
        }
        if differing.is_empty() {
            out.push_str(&format!("  {name:<width$}  {value}\n"));
            continue;
        }
        diffs += 1;
        out.push_str(&format!("! {name:<width$}  DIFFERS\n"));
        out.push_str(&format!("      plyd:     {value}\n"));
        for (w, theirs) in differing {
            let v = theirs.map_or("(missing)", String::as_str);
            out.push_str(&format!("      window {w}: {v}\n"));
            if let Some(at) = theirs.and_then(|t| first_difference(value, t)) {
                out.push_str(&format!("      first difference at: {at}\n"));
            }
        }
    }
    // A line only a window has (a cell row the daemon didn't list).
    for rep in &r.replicas {
        for (k, v) in &rep.lines {
            if !k.starts_with('~') && !r.daemon.iter().any(|(dk, _)| dk == k) {
                diffs += 1;
                out.push_str(&format!("! {k}  only in window {}: {v}\n", rep.window));
            }
        }
    }
    for rep in r.replicas.iter().filter(|rep| rep.lines.is_empty()) {
        out.push_str(&format!(
            "  window {} has no replica of this pane\n",
            rep.window
        ));
    }
    let missing = (r.windows as usize).saturating_sub(r.replicas.len());
    if missing > 0 {
        out.push_str(&format!(
            "  {missing} window(s) did not answer in time (asleep, or resyncing)\n"
        ));
    }
    if r.output_moved {
        out.push_str(
            "  the pane printed while this was read: a difference may be output still on \
             its way; run it again\n",
        );
    }
    out.push_str(&match (diffs, r.replicas.is_empty()) {
        (_, true) => "no window replica to compare with\n".to_string(),
        (0, false) => "plyd and every window agree\n".to_string(),
        (n, false) => format!("{n} difference(s) between plyd and a window\n"),
    });
    (out, diffs)
}

/// The first space-separated token where two cell rows part, for a long
/// row that differs in one cell.
fn first_difference(a: &str, b: &str) -> Option<String> {
    let (ta, tb): (Vec<&str>, Vec<&str>) = (a.split(' ').collect(), b.split(' ').collect());
    if ta.len() < 3 {
        return None;
    }
    let i = ta
        .iter()
        .zip(&tb)
        .position(|(x, y)| x != y)
        .or_else(|| (ta.len() != tb.len()).then_some(ta.len().min(tb.len())))?;
    Some(format!(
        "plyd {} / window {}",
        ta.get(i).unwrap_or(&"(end)"),
        tb.get(i).unwrap_or(&"(end)")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ply_protocol::{PaneId, ReplicaReport};

    fn lines(t: &ply_term::Term) -> Vec<(String, String)> {
        t.inspect()
    }

    #[test]
    fn agreeing_terms_report_no_difference() {
        let mut t = ply_term::Term::new(3, 10);
        t.feed(b"$ ls");
        let r = PaneStateReport {
            pane: PaneId(4),
            session: "main".into(),
            daemon: lines(&t),
            replicas: vec![ReplicaReport {
                window: 1,
                lines: lines(&t),
            }],
            windows: 1,
            output_moved: false,
        };
        let (text, diffs) = format_report(&r);
        assert_eq!(diffs, 0, "{text}");
        assert!(text.contains("pane 4 in session \"main\""));
        assert!(text.contains("plyd and every window agree"));
        assert!(!text.contains('!'));
    }

    /// A replica one column off and missing the wrap: both flagged, with
    /// the cell where the rows part.
    #[test]
    fn a_diverged_replica_is_flagged_line_by_line() {
        let mut d = ply_term::Term::new(3, 5);
        d.feed(b"abcde");
        let mut w = ply_term::Term::new(3, 5);
        w.feed(b"abcdX\x1b[K");
        let r = PaneStateReport {
            pane: PaneId(1),
            session: "s".into(),
            daemon: lines(&d),
            replicas: vec![ReplicaReport {
                window: 1,
                lines: lines(&w),
            }],
            windows: 2,
            output_moved: true,
        };
        let (text, diffs) = format_report(&r);
        assert!(diffs >= 2, "{text}");
        assert!(text.contains("! pending wrap"), "{text}");
        assert!(
            text.contains("first difference at: plyd 5:'e'/1 / window"),
            "{text}"
        );
        assert!(text.contains("1 window(s) did not answer"));
        assert!(text.contains("run it again"));
    }
}
