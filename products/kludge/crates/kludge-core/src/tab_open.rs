//! `kludge --tab <tab> [--request <path>] [--profile <p>]` and its sugar
//! `kl http open <path> [--profile <p>]` (7.4, Pluck's "Open in Kludge"):
//! a new session with the tab in front and, for the HTTP tab, a saved
//! request opened and a profile pinned. Parsed here (pure), carried as
//! `ClientMsg::OpenTab { name, targets }` (`pin:<p>` then
//! `request:<path>`, protocol 20) and handed to the tab's
//! `Tab::open_target` by `App::open_tab_with`. Nothing is sent or saved.

use kludge_tab_api::{TARGET_PIN, TARGET_REQUEST};

use crate::cli_out::Args;

/// The tab a new session lands on, and what it is asked to open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TabOpen {
    /// The `[ui] tabs` key (`http`).
    pub key: &'static str,
    /// `--request`: a `collection/folder/name` path (`kl http show`'s).
    pub request: Option<String>,
    /// `--profile`: the HTTP profile to pin.
    pub profile: Option<String>,
}

impl TabOpen {
    /// Tab `key` with nothing to open (`kl e`, `kludge --tab git`).
    pub(crate) fn plain(key: &'static str) -> Self {
        Self {
            key,
            request: None,
            profile: None,
        }
    }

    /// What `ClientMsg::OpenTab` carries for the tab, in order: the pin
    /// first (the request then opens under it), then the request.
    pub(crate) fn targets(&self) -> Vec<String> {
        let pin = self.profile.iter().map(|p| format!("{TARGET_PIN}{p}"));
        let req = self.request.iter().map(|r| format!("{TARGET_REQUEST}{r}"));
        pin.chain(req).collect()
    }
}

/// `--tab`'s usage, named in its errors.
pub(crate) const TAB_USAGE: &str =
    "kludge --tab <tab> [--request <collection/folder/name>] [--profile <p>]";

/// The words after `kludge --tab` / `-t`. An error is one line (exit 2).
pub(crate) fn parse_tab(args: &[String]) -> Result<TabOpen, String> {
    let mut a = Args::new(args);
    let request = a.value(&["--request"]).map_err(|u| u.0)?;
    let profile = a.value(&["--profile"]).map_err(|u| u.0)?;
    let pos = a
        .positionals(0, 1)
        .map_err(|u| format!("--tab: {u} - {TAB_USAGE}"))?;
    let Some(arg) = pos.first() else {
        return Err(format!(
            "--tab needs a tab - one of {}",
            crate::tab_choices()
        ));
    };
    let Some(key) = kludge_tab_api::tab_for_arg(arg) else {
        return Err(crate::unknown_tab_message(arg));
    };
    for (flag, given) in [("--request", &request), ("--profile", &profile)] {
        if given.is_some() && key != "http" {
            return Err(format!(
                "{flag} needs the http tab (kludge --tab http {flag} <...>), not {key}"
            ));
        }
        if given.as_deref().is_some_and(|v| v.trim().is_empty()) {
            return Err(format!("{flag} needs a value - {TAB_USAGE}"));
        }
    }
    Ok(TabOpen {
        key,
        request,
        profile,
    })
}

/// `kludge http open`'s usage (its usage errors, `http --help`, the
/// completion's flags).
#[cfg(feature = "tab-http")]
pub(crate) const OPEN_USAGE: &str = "\
kludge http open <path> [--profile p]
A new session on the HTTP tab with request <path> (collection/folder/name,
as `http show` takes it) open in its request tab - `kludge --tab http
--request <path>`; --profile pins the tab's HTTP profile. Nothing is sent
or saved; a path or profile not found is said on the tab's status line.";

/// The words after `kludge http open`.
#[cfg(feature = "tab-http")]
pub(crate) fn parse_http_open(args: &[String]) -> Result<TabOpen, crate::cli_out::Usage> {
    use crate::cli_out::Usage;
    let mut a = Args::new(args);
    let profile = a.value(&["--profile", "--env"])?;
    let pos = a.positionals(1, 1)?;
    let path = pos[0].trim();
    if path.is_empty() {
        return Err(Usage("the <path> is empty".into()));
    }
    if profile.as_deref().is_some_and(|p| p.trim().is_empty()) {
        return Err(Usage("--profile needs a value".into()));
    }
    Ok(TabOpen {
        key: "http",
        request: Some(path.to_string()),
        profile,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn tab_targets_are_the_pin_then_the_request() {
        let open = TabOpen {
            key: "http",
            request: Some("api/users/POST /v1/items".into()),
            profile: Some("qa".into()),
        };
        assert_eq!(
            open.targets(),
            ["pin:qa", "request:api/users/POST /v1/items"]
        );
        assert!(TabOpen::plain("git").targets().is_empty());
    }

    #[test]
    fn the_core_tabs_parse_without_a_request() {
        assert_eq!(parse_tab(&s(&["e"])).unwrap(), TabOpen::plain("editor"));
        assert_eq!(parse_tab(&s(&["GIT"])).unwrap(), TabOpen::plain("git"));
        let e = parse_tab(&s(&[])).unwrap_err();
        assert!(e.starts_with("--tab needs a tab - one of e editor"), "{e}");
        let e = parse_tab(&s(&["zz"])).unwrap_err();
        assert!(e.starts_with("unknown tab \"zz\" - one of "), "{e}");
        let e = parse_tab(&s(&["e", "x"])).unwrap_err();
        assert_eq!(e, format!("--tab: unexpected `x` - {TAB_USAGE}"));
        let e = parse_tab(&s(&["e", "--nope"])).unwrap_err();
        assert_eq!(e, format!("--tab: unknown flag `--nope` - {TAB_USAGE}"));
    }

    /// `--request` / `--profile` need the HTTP tab; a missing or empty
    /// value is an error.
    #[test]
    fn request_and_profile_need_the_http_tab() {
        let e = parse_tab(&s(&["git", "--request", "api/ping"])).unwrap_err();
        assert_eq!(
            e,
            "--request needs the http tab (kludge --tab http --request <...>), not git"
        );
        let e = parse_tab(&s(&["e", "--profile", "qa"])).unwrap_err();
        assert!(e.starts_with("--profile needs the http tab"), "{e}");
        let e = parse_tab(&s(&["h", "--request"])).unwrap_err();
        assert_eq!(e, "--request needs a value");
        let e = parse_tab(&s(&["h", "--request", " "])).unwrap_err();
        assert_eq!(e, format!("--request needs a value - {TAB_USAGE}"));
    }

    #[cfg(feature = "tab-http")]
    #[test]
    fn http_takes_a_request_and_a_profile() {
        let want = TabOpen {
            key: "http",
            request: Some("api/users/POST /v1/items".into()),
            profile: Some("qa".into()),
        };
        for args in [
            &[
                "h",
                "--request",
                "api/users/POST /v1/items",
                "--profile",
                "qa",
            ][..],
            &["--request=api/users/POST /v1/items", "http", "--profile=qa"],
        ] {
            assert_eq!(parse_tab(&s(args)).unwrap(), want, "{args:?}");
        }
        let only = parse_tab(&s(&["http", "--profile", "qa"])).unwrap();
        assert_eq!(only.targets(), ["pin:qa"]);
        // `kl http open`: the same, the path its one positional.
        assert_eq!(
            parse_http_open(&s(&["api/users/POST /v1/items", "--profile", "qa"])).unwrap(),
            want
        );
        assert_eq!(
            parse_http_open(&s(&["api/ping"])).unwrap().targets(),
            ["request:api/ping"]
        );
    }

    /// `kl http open` with no path, two, an empty one or a stray flag is a
    /// usage error: exit 2 with the usage on stderr.
    #[cfg(feature = "tab-http")]
    #[test]
    fn http_open_without_a_path_is_a_usage_error() {
        use crate::cli_out::{EXIT_USAGE, Out};
        for (args, why) in [
            (&[][..], "missing an argument"),
            (&["a", "b"], "unexpected `b`"),
            (&[" "], "the <path> is empty"),
            (&["a", "--nope"], "unknown flag `--nope`"),
            (&["a", "--profile"], "--profile needs a value"),
        ] {
            let u = parse_http_open(&s(args)).unwrap_err();
            assert_eq!(u.0, why, "{args:?}");
            let out = Out::usage_error(OPEN_USAGE, format_args!("http open: {u}"));
            assert_eq!(out.code(), EXIT_USAGE);
            assert_eq!(out.notes[0], format!("http open: {why}"));
            assert!(
                out.notes
                    .iter()
                    .any(|l| l.contains("kludge http open <path>"))
            );
        }
    }
}
