//! The listener list as the picker shows it, without egui: one card per
//! process (all its ports), cards grouped by [`AppCategory`], identical
//! siblings collapsed, a filter. Pure functions of the listener list, so
//! the order is the same on every refresh.

use std::collections::BTreeMap;
use std::net::IpAddr;
use std::path::Path;

use earwig_core::{AppCategory, AppInfo, Listener, ProcessFacts, ProjectNaming};

/// One process.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Card {
    pub pid: u32,
    /// Its listening ports, ascending.
    pub ports: Vec<u16>,
    /// (port, addresses) for the tooltip.
    pub bound: Vec<(u16, Vec<IpAddr>)>,
    pub name: String,
    pub command: String,
    pub app: AppInfo,
    /// Lowercase text the filter searches.
    haystack: String,
}

impl Card {
    /// The second line's text: the short label, else the process name.
    pub fn subtitle(&self) -> &str {
        if !self.app.label.is_empty() {
            &self.app.label
        } else {
            &self.name
        }
    }

    /// Ports as `:8000 :8001`.
    pub fn ports_text(&self) -> String {
        self.ports
            .iter()
            .map(|p| format!(":{p}"))
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// The accessible name: title and ports (`apiserver :8000`).
    pub fn access_label(&self) -> String {
        format!("{} {}", self.app.title, self.ports_text())
    }

    /// Siblings (same group, name and label) collapse into one row. Not
    /// by executable: an updated tool's older processes may have none
    /// readable.
    pub fn sibling_key(&self) -> String {
        format!(
            "{}|{}|{}",
            self.app.category.as_str(),
            self.app.title,
            self.app.label
        )
    }

    fn sort_port(&self) -> u16 {
        self.ports.first().copied().unwrap_or(u16::MAX)
    }
}

/// The listeners as cards, one per process, in pid order. A listener
/// without [`AppInfo`] (an SDK user's own list) is classified from its
/// name and command line alone.
#[cfg(test)]
pub(crate) fn cards(listeners: &[Listener], home: Option<&str>) -> Vec<Card> {
    cards_named(listeners, home, ProjectNaming::Folder)
}

/// [`cards`], with your projects titled per `naming` (folder or package
/// name); the filter matches both names either way.
pub(crate) fn cards_named(
    listeners: &[Listener],
    home: Option<&str>,
    naming: ProjectNaming,
) -> Vec<Card> {
    let mut by_pid: BTreeMap<u32, Card> = BTreeMap::new();
    for l in listeners {
        let c = by_pid.entry(l.pid).or_insert_with(|| {
            let app = l.app.clone().unwrap_or_else(|| {
                AppInfo::classify(
                    &ProcessFacts {
                        name: &l.name,
                        command: &l.command,
                        home,
                        ..ProcessFacts::default()
                    },
                    &|_: &Path| false,
                )
            });
            Card {
                pid: l.pid,
                ports: Vec::new(),
                bound: Vec::new(),
                name: l.name.clone(),
                command: l.command.clone(),
                app,
                haystack: String::new(),
            }
        });
        if !c.ports.contains(&l.port) {
            c.ports.push(l.port);
            c.bound.push((l.port, l.addresses.clone()));
        }
    }
    let mut out: Vec<Card> = by_pid.into_values().collect();
    for c in &mut out {
        c.app.title = c.app.display_title(naming).to_string();
        c.ports.sort_unstable();
        c.bound.sort_by_key(|b| b.0);
        c.haystack = [
            c.app.title.as_str(),
            c.app.label.as_str(),
            c.app.project.as_deref().unwrap_or(""),
            c.app.package.as_deref().unwrap_or(""),
            c.app.runtime.as_str(),
            c.name.as_str(),
            c.command.as_str(),
            c.app.cwd.as_deref().unwrap_or(""),
            c.app.exe.as_deref().unwrap_or(""),
            &c.pid.to_string(),
            &c.ports_text(),
        ]
        .join("\n")
        .to_lowercase();
    }
    out
}

/// The filter's terms: words, lowercase. A card matches when every term
/// is in its project, name, label, port, pid, command, cwd or executable.
pub(crate) fn terms(filter: &str) -> Vec<String> {
    filter.split_whitespace().map(str::to_lowercase).collect()
}

pub(crate) fn matches(c: &Card, terms: &[String]) -> bool {
    terms.iter().all(|t| c.haystack.contains(t.as_str()))
}

/// A row of a group: one card, or identical siblings under one row
/// (`claude ×4`). Indexes into the card list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Row {
    One(usize),
    Siblings { key: String, members: Vec<usize> },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Group {
    pub category: AppCategory,
    pub rows: Vec<Row>,
    /// Processes shown in the group.
    pub processes: usize,
}

/// Cards in display order within a category: your projects newest first
/// (what you just started is on top), the others by name; then by port
/// and pid. Depends only on the cards, so refreshes do not reorder.
fn order(cards: &[Card], idx: &mut [usize], category: AppCategory) {
    idx.sort_by(|&a, &b| {
        let (x, y) = (&cards[a], &cards[b]);
        let by_kind = if category == AppCategory::Project {
            y.app.started_ms.cmp(&x.app.started_ms)
        } else {
            x.app.title.to_lowercase().cmp(&y.app.title.to_lowercase())
        };
        by_kind
            .then(x.sort_port().cmp(&y.sort_port()))
            .then(x.pid.cmp(&y.pid))
    });
}

/// Every category's group, in [`AppCategory::ALL`] order (empty ones
/// included). While filtering, siblings are not collapsed: each match
/// shows.
pub(crate) fn groups(cards: &[Card], filter: &str) -> Vec<Group> {
    let terms = terms(filter);
    AppCategory::ALL
        .into_iter()
        .map(|category| {
            let mut idx: Vec<usize> = (0..cards.len())
                .filter(|&i| cards[i].app.category == category && matches(&cards[i], &terms))
                .collect();
            order(cards, &mut idx, category);
            let processes = idx.len();
            let rows = if terms.is_empty() {
                collapse(cards, &idx)
            } else {
                idx.into_iter().map(Row::One).collect()
            };
            Group {
                category,
                rows,
                processes,
            }
        })
        .collect()
}

/// Siblings (two or more cards with one key) as one row, where the first
/// of them would be.
fn collapse(cards: &[Card], idx: &[usize]) -> Vec<Row> {
    let mut members: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for &i in idx {
        members.entry(cards[i].sibling_key()).or_default().push(i);
    }
    let mut rows = Vec::new();
    for &i in idx {
        let key = cards[i].sibling_key();
        match members.get(&key) {
            Some(m) if m.len() > 1 => {
                if m[0] == i {
                    rows.push(Row::Siblings {
                        key,
                        members: m.clone(),
                    });
                }
            }
            _ => rows.push(Row::One(i)),
        }
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    fn l(port: u16, pid: u32, name: &str, command: &str) -> Listener {
        Listener {
            port,
            pid,
            name: name.into(),
            command: command.into(),
            addresses: vec!["127.0.0.1".parse().unwrap()],
            ..Listener::default()
        }
    }

    /// Listeners shaped like the real machine's, with AppInfo from the
    /// core classifier over a small fake file system.
    fn machine() -> Vec<Listener> {
        let markers = [
            "/Users/dev/source/python/apiserver/pyproject.toml",
            "/Users/dev/source/poc/signalsreport/Cargo.toml",
        ];
        let exists = move |p: &Path| markers.iter().any(|m| Path::new(m) == p);
        let mut out = Vec::new();
        for (port, pid, name, command, cwd, started) in [
            (
                8000,
                75435,
                "python3.13",
                "/Users/dev/source/python/apiserver/.venv/bin/python3 server.py",
                Some("/Users/dev/source/python/apiserver"),
                Some(300),
            ),
            (
                7880,
                1269,
                "signals-portal",
                "/Users/dev/source/poc/signalsreport/target/release/signals-portal",
                None,
                Some(100),
            ),
            (
                11434,
                1266,
                "ollama",
                "/opt/homebrew/opt/ollama/bin/ollama serve",
                None,
                None,
            ),
            (
                8888,
                1519,
                "gvproxy",
                "/opt/homebrew/Cellar/podman/6.1.4/libexec/podman/gvproxy -mtu 1500",
                None,
                None,
            ),
            (
                59401,
                1519,
                "gvproxy",
                "/opt/homebrew/Cellar/podman/6.1.4/libexec/podman/gvproxy -mtu 1500",
                None,
                None,
            ),
            (49483, 3002, "claude", "claude", None, None),
            (51461, 82500, "claude", "claude", None, None),
            (54818, 73408, "claude", "claude", None, None),
            (65192, 54068, "claude", "claude", None, None),
            (
                5000,
                710,
                "ControlCenter",
                "/System/Library/CoreServices/ControlCenter.app/Contents/MacOS/ControlCenter",
                None,
                None,
            ),
            (
                7000,
                710,
                "ControlCenter",
                "/System/Library/CoreServices/ControlCenter.app/Contents/MacOS/ControlCenter",
                None,
                None,
            ),
            (
                7679,
                36530,
                "Google Drive",
                "/Applications/Google Drive.app/Contents/MacOS/Google Drive --single_process",
                None,
                None,
            ),
        ] {
            let mut x = l(port, pid, name, command);
            let mut app = AppInfo::classify(
                &ProcessFacts {
                    name,
                    command,
                    cwd,
                    home: Some("/Users/dev"),
                    ..ProcessFacts::default()
                },
                &exists,
            );
            app.started_ms = started;
            x.app = Some(app);
            out.push(x);
        }
        out
    }

    fn titles(cards: &[Card], g: &Group) -> Vec<String> {
        g.rows
            .iter()
            .map(|r| match r {
                Row::One(i) => cards[*i].access_label(),
                Row::Siblings { members, .. } => {
                    format!("{} x{}", cards[members[0]].app.title, members.len())
                }
            })
            .collect()
    }

    #[test]
    fn one_card_per_process_with_all_its_ports() {
        let c = cards(&machine(), Some("/Users/dev"));
        let gv = c.iter().find(|c| c.pid == 1519).unwrap();
        assert_eq!(gv.ports, vec![8888, 59401]);
        assert_eq!(gv.access_label(), "gvproxy :8888 :59401");
        let cc = c.iter().find(|c| c.pid == 710).unwrap();
        assert_eq!(cc.ports, vec![5000, 7000]);
        assert_eq!(c.len(), 10);
    }

    #[test]
    fn grouped_projects_first_newest_on_top() {
        let c = cards(&machine(), Some("/Users/dev"));
        let g = groups(&c, "");
        let cats: Vec<AppCategory> = g.iter().map(|g| g.category).collect();
        assert_eq!(cats, AppCategory::ALL.to_vec());
        assert_eq!(
            titles(&c, &g[0]),
            vec!["apiserver :8000", "signalsreport :7880"]
        );
        assert_eq!(
            titles(&c, &g[1]),
            vec!["claude x4", "gvproxy :8888 :59401", "ollama :11434"]
        );
        assert_eq!(g[1].processes, 6);
        assert_eq!(titles(&c, &g[2]), vec!["Google Drive :7679"]);
        assert_eq!(titles(&c, &g[3]), vec!["ControlCenter :5000 :7000"]);
    }

    #[test]
    fn identical_siblings_collapse_and_keep_their_order() {
        let c = cards(&machine(), Some("/Users/dev"));
        let g = groups(&c, "");
        let Row::Siblings { members, .. } = &g[1].rows[0] else {
            panic!("claude siblings collapsed: {:?}", g[1].rows);
        };
        let pids: Vec<u32> = members.iter().map(|&i| c[i].pid).collect();
        // By port within the siblings.
        assert_eq!(pids, vec![3002, 82500, 73408, 54068]);
        // Also when one of them has a known executable and the others not.
        let mut mixed = machine();
        for l in mixed.iter_mut().filter(|l| l.pid == 54068) {
            l.app.as_mut().unwrap().exe =
                Some("/opt/homebrew/Caskroom/claude-code@latest/2.1.352/claude".into());
        }
        let cm = cards(&mixed, Some("/Users/dev"));
        let gm = groups(&cm, "");
        assert!(matches!(&gm[1].rows[0], Row::Siblings { members, .. } if members.len() == 4));
        // One claude alone is a plain row.
        let one: Vec<Listener> = machine()
            .into_iter()
            .filter(|l| l.name != "claude" || l.pid == 3002)
            .collect();
        let c1 = cards(&one, Some("/Users/dev"));
        let g1 = groups(&c1, "");
        assert!(g1[1].rows.iter().all(|r| matches!(r, Row::One(_))));
    }

    #[test]
    fn order_is_stable_across_refreshes() {
        let a = machine();
        let mut b = a.clone();
        b.reverse();
        let (ca, cb) = (cards(&a, None), cards(&b, None));
        let (ga, gb) = (groups(&ca, ""), groups(&cb, ""));
        for (x, y) in ga.iter().zip(&gb) {
            assert_eq!(titles(&ca, x), titles(&cb, y));
        }
        // A newly started project goes on top; the rest keep their order.
        let mut c = a.clone();
        let mut new = l(
            5173,
            9020,
            "node",
            "node /Users/dev/shop/web/node_modules/.bin/vite",
        );
        let mut app = AppInfo::classify(
            &ProcessFacts {
                name: "node",
                command: &new.command,
                cwd: Some("/Users/dev/shop/web"),
                home: Some("/Users/dev"),
                ..ProcessFacts::default()
            },
            &|_: &Path| false,
        );
        app.started_ms = Some(900);
        new.app = Some(app);
        c.push(new);
        let cc = cards(&c, None);
        let gc = groups(&cc, "");
        assert_eq!(
            titles(&cc, &gc[0]),
            vec!["web :5173", "apiserver :8000", "signalsreport :7880"]
        );
        // A process gaining a port keeps its place.
        let mut d = a.clone();
        d.push(l(8001, 75435, "python3.13", ""));
        let cd = cards(&d, None);
        let gd = groups(&cd, "");
        assert_eq!(
            titles(&cd, &gd[0]),
            vec!["apiserver :8000 :8001", "signalsreport :7880"]
        );
    }

    #[test]
    fn filter_matches_project_name_port_command_cwd() {
        let c = cards(&machine(), Some("/Users/dev"));
        let shown = |f: &str| -> Vec<String> {
            groups(&c, f)
                .iter()
                .flat_map(|g| titles(&c, g))
                .collect::<Vec<_>>()
        };
        assert_eq!(shown("apiserver"), vec!["apiserver :8000"]);
        assert_eq!(shown("8000"), vec!["apiserver :8000"]);
        assert_eq!(shown(":7880"), vec!["signalsreport :7880"]);
        assert_eq!(shown("SERVER.PY"), vec!["apiserver :8000"]);
        assert_eq!(shown("python"), vec!["apiserver :8000"]);
        assert_eq!(shown("source/python"), vec!["apiserver :8000"]);
        assert_eq!(shown("75435"), vec!["apiserver :8000"]);
        // Every term must match.
        assert_eq!(shown("podman 59401"), vec!["gvproxy :8888 :59401"]);
        assert!(shown("podman 8000").is_empty());
        // Filtering shows siblings one by one.
        assert_eq!(shown("claude").len(), 4);
        assert!(shown("no-such-thing").is_empty());
    }

    #[test]
    fn listeners_without_app_info_are_classified() {
        let c = cards(
            &[l(
                7000,
                611,
                "ControlCenter",
                "/System/Library/CoreServices/ControlCenter.app/Contents/MacOS/ControlCenter",
            )],
            None,
        );
        assert_eq!(c[0].app.category, AppCategory::System);
    }
}
