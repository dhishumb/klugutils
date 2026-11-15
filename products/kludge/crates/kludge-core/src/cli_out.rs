//! The output contract every quick-access verb (`kl <area> <verb>`,
//! `docs/plans/cli-quick-access.md` section 4) shares, so six areas print
//! alike and a script can rely on it:
//!
//! - **Data on stdout, messages on stderr.** A verb builds an [`Out`]:
//!   `stdout` is the data (plain text, ASCII, one record per line, aligned
//!   columns - [`table`] - or one JSON value with `--json`), `notes` are
//!   stderr lines. Nothing prints until [`Out::emit`].
//! - **`--json` on every verb.** Build the text and the JSON value
//!   together and let [`Out::data`] pick (an array for lists, stable field
//!   names).
//! - **Exit codes.** [`EXIT_OK`] 0; [`EXIT_FAILED`] 1 when the thing
//!   failed (not found, a check failed, a non-2xx with `--fail`):
//!   [`Out::failure`] or `failed = true`; [`EXIT_USAGE`] 2 for a usage
//!   error, with the verb's help on stderr: [`Out::usage_error`];
//!   [`EXIT_NEEDS_AUTH`] 3 when the thing needs auth the caller did not
//!   give (7.7: `kludge http import <url>` answered 401 / 403 - retry with
//!   `--preset` / `--token -`): [`Out::needs_auth`].
//! - **Arguments.** [`Args`] takes the flags a verb knows out of its
//!   arguments (`--x v`, `--x=v`, repeated values, numbers), then the
//!   positionals; anything unknown is a [`Usage`] error. [`Args::common`]
//!   reads `--json` and `--profile <name>` (alias `--env`, as `http run`
//!   has it); a verb with no profile uses the store's `[profiles] active`
//!   (`config.profiles.starting_profile()`, as `cloud check` does).
//!
//! A verb is a pure-ish `fn(&Env, &[String]) -> Out` over a store the
//! caller opens (`http_cmd::run_verb` over a `CliEnv` is the pattern), so
//! the tests drive it in-process over a temp store (`cli_out::tests`
//! checks every verb's `--json` and usage error in one table; later areas
//! add their rows there).
//!
//! **Build gate.** The contract is in every build: `kg show` and
//! `profile show | set | unset` (core verbs) use `Out`'s exits, `Args`,
//! `Usage` and [`table`] in the slim build too.
//! Only what no core verb uses - [`stdout_is_tty`],
//! [`Args::number`], [`Args::common`] / [`Common`] - sits behind
//! `any(feature = "tab-http", feature = "tab-notes", feature =
//! "tab-cloud")`, so the slim build has no dead code; a core verb that
//! starts using one of them drops its gate.

/// What a command prints: `stdout` (data), `notes` (stderr lines, printed
/// as they are), and how it ends. `value` is the `--json` value, built
/// whichever was asked (tests read it).
#[derive(Debug, Default)]
pub(crate) struct Out {
    pub stdout: String,
    pub notes: Vec<String>,
    /// Exit 1.
    pub failed: bool,
    /// Exit 2 (wins over `failed` and `needs_auth`).
    pub usage: bool,
    /// Exit 3 (wins over `failed`): needs auth.
    pub needs_auth: bool,
    pub value: serde_json::Value,
}

impl Out {
    /// `stdout` = the value as JSON with `json`, else `text`.
    pub(crate) fn print(mut self, json: bool, text: String) -> Self {
        self.stdout = if json { json_text(&self.value) } else { text };
        self
    }
}

/// `v` pretty-printed, with a trailing newline.
pub(crate) fn json_text(v: &serde_json::Value) -> String {
    let mut s = serde_json::to_string_pretty(v).unwrap_or_default();
    s.push('\n');
    s
}

pub(crate) use quick::*;

/// The verbs' half of the contract (see the build gate above).
mod quick {
    use super::Out;

    /// Success.
    pub(crate) const EXIT_OK: i32 = 0;
    /// The thing failed: not found, a check failed, a non-2xx with `--fail`.
    pub(crate) const EXIT_FAILED: i32 = 1;
    /// A usage error (unknown flag, missing argument): the verb's help went to
    /// stderr.
    pub(crate) const EXIT_USAGE: i32 = 2;
    /// The thing needs auth the caller did not give (a 401 / 403): retry
    /// with a credential (`kludge http import <url>`'s `--preset` /
    /// `--token -`).
    pub(crate) const EXIT_NEEDS_AUTH: i32 = 3;

    impl Out {
        /// Data: `value` as JSON with `json`, else `text`.
        pub(crate) fn data(json: bool, value: serde_json::Value, text: String) -> Self {
            Self {
                value,
                ..Self::default()
            }
            .print(json, text)
        }

        /// The thing failed (exit 1) for `why` (one stderr line).
        pub(crate) fn failure(why: impl Into<String>) -> Self {
            Self {
                notes: vec![why.into()],
                failed: true,
                ..Self::default()
            }
        }

        /// A usage error (exit 2): `why`, then the verb's `help`, on stderr.
        pub(crate) fn usage_error(help: &str, why: impl std::fmt::Display) -> Self {
            let mut notes = vec![format!("{why}"), String::new(), "usage:".into()];
            notes.extend(help.lines().map(|l| format!("  {}", l.trim_start())));
            Self {
                notes,
                usage: true,
                ..Self::default()
            }
        }

        /// It needs auth (exit 3) - `why` is one stderr line.
        #[cfg(feature = "tab-http")]
        pub(crate) fn needs_auth(why: impl Into<String>) -> Self {
            Self {
                notes: vec![why.into()],
                needs_auth: true,
                ..Self::default()
            }
        }

        /// One more stderr line.
        pub(crate) fn note(mut self, line: impl Into<String>) -> Self {
            self.notes.push(line.into());
            self
        }

        /// The exit code.
        pub(crate) fn code(&self) -> i32 {
            if self.usage {
                EXIT_USAGE
            } else if self.needs_auth {
                EXIT_NEEDS_AUTH
            } else if self.failed {
                EXIT_FAILED
            } else {
                EXIT_OK
            }
        }

        /// Print it - the notes on stderr, then the data on stdout, both
        /// flushed - and return the exit code.
        pub(crate) fn emit(self) -> i32 {
            use std::io::Write;
            {
                let mut err = std::io::stderr().lock();
                for n in &self.notes {
                    let _ = writeln!(err, "{n}");
                }
                let _ = err.flush();
            }
            let mut out = std::io::stdout().lock();
            let _ = out.write_all(self.stdout.as_bytes());
            let _ = out.flush();
            self.code()
        }
    }

    /// End the process with `code` (0 returns, so `main` tears down as usual).
    pub(crate) fn exit(code: i32) -> color_eyre::Result<()> {
        if code != EXIT_OK {
            use std::io::Write;
            let _ = std::io::stdout().flush();
            let _ = std::io::stderr().flush();
            std::process::exit(code);
        }
        Ok(())
    }

    /// `rows` as aligned columns: two spaces between, the last column
    /// unpadded, one row per line (character widths: callers keep cells
    /// ASCII).
    pub(crate) fn table(rows: &[Vec<String>]) -> String {
        let cols = rows.iter().map(Vec::len).max().unwrap_or(0);
        let mut width = vec![0usize; cols];
        for r in rows {
            for (i, c) in r.iter().enumerate() {
                width[i] = width[i].max(c.chars().count());
            }
        }
        let mut out = String::new();
        for r in rows {
            let mut line = String::new();
            for (i, c) in r.iter().enumerate() {
                if i > 0 {
                    line.push_str("  ");
                }
                line.push_str(c);
                if i + 1 < r.len() {
                    let pad = width[i] - c.chars().count();
                    line.extend(std::iter::repeat_n(' ', pad));
                }
            }
            out.push_str(line.trim_end());
            out.push('\n');
        }
        out
    }

    /// Whether stdout is a terminal (a body is pretty-printed only then).
    #[cfg(any(feature = "tab-http", feature = "tab-notes", feature = "tab-cloud"))]
    pub(crate) fn stdout_is_tty() -> bool {
        use std::io::IsTerminal;
        std::io::stdout().is_terminal()
    }

    /// A usage error's message.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub(crate) struct Usage(pub String);

    impl std::fmt::Display for Usage {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str(&self.0)
        }
    }

    /// `--json` and `--profile` / `--env`, which every verb reads.
    #[cfg(any(feature = "tab-http", feature = "tab-notes", feature = "tab-cloud"))]
    #[derive(Debug, Clone, Default, PartialEq, Eq)]
    pub(crate) struct Common {
        pub json: bool,
        pub profile: Option<String>,
    }

    /// A verb's arguments, taken flag by flag: each `flag` / `value` call
    /// removes what it matched; [`Args::positionals`] then fails on any flag
    /// left (an unknown one). `--` ends the flags: everything after it is
    /// positional and no call looks at it.
    #[derive(Debug, Clone)]
    pub(crate) struct Args {
        args: Vec<String>,
        /// Index of `--` in `args` (`args.len()` when none).
        end: usize,
    }

    impl Args {
        /// Over `args` (the words after the verb).
        pub(crate) fn new(args: &[String]) -> Self {
            let args = args.to_vec();
            let end = args.iter().position(|a| a == "--").unwrap_or(args.len());
            Self { args, end }
        }

        fn remove(&mut self, i: usize) -> String {
            self.end -= 1;
            self.args.remove(i)
        }

        /// Whether any of the switches `names` was given (all occurrences
        /// taken).
        pub(crate) fn flag(&mut self, names: &[&str]) -> bool {
            let mut seen = false;
            let mut i = 0;
            while i < self.end {
                if names.contains(&self.args[i].as_str()) {
                    self.remove(i);
                    seen = true;
                } else {
                    i += 1;
                }
            }
            seen
        }

        /// Every value of the options `names` (`--x v` or `--x=v`), in order.
        pub(crate) fn values(&mut self, names: &[&str]) -> Result<Vec<String>, Usage> {
            let mut out = Vec::new();
            let mut i = 0;
            while i < self.end {
                let a = self.args[i].clone();
                if names.contains(&a.as_str()) {
                    if i + 1 >= self.end {
                        return Err(Usage(format!("{a} needs a value")));
                    }
                    self.remove(i);
                    out.push(self.remove(i));
                } else if let Some((n, v)) = a.split_once('=')
                    && n.starts_with("--")
                    && names.contains(&n)
                {
                    self.remove(i);
                    out.push(v.to_string());
                } else {
                    i += 1;
                }
            }
            Ok(out)
        }

        /// The value of the option `names` (the last when repeated).
        pub(crate) fn value(&mut self, names: &[&str]) -> Result<Option<String>, Usage> {
            Ok(self.values(names)?.pop())
        }

        /// The number given to `names`, else `default`.
        pub(crate) fn number(&mut self, names: &[&str], default: usize) -> Result<usize, Usage> {
            match self.value(names)? {
                None => Ok(default),
                Some(v) => v
                    .parse()
                    .map_err(|_| Usage(format!("{}: not a number: {v}", names[0]))),
            }
        }

        /// `--json`, and `--profile <name>` / `--env <name>`.
        #[cfg(any(feature = "tab-http", feature = "tab-notes", feature = "tab-cloud"))]
        pub(crate) fn common(&mut self) -> Result<Common, Usage> {
            Ok(Common {
                json: self.flag(&["--json"]),
                profile: self.value(&["--profile", "--env"])?,
            })
        }

        /// What is left: between `min` and `max` positionals (the words after
        /// `--` count). An unknown flag is a usage error.
        pub(crate) fn positionals(self, min: usize, max: usize) -> Result<Vec<String>, Usage> {
            if let Some(f) = self.args[..self.end]
                .iter()
                .find(|a| a.starts_with('-') && a.len() > 1)
            {
                return Err(Usage(format!("unknown flag `{f}`")));
            }
            let pos: Vec<String> = self
                .args
                .iter()
                .enumerate()
                .filter(|(i, _)| *i != self.end)
                .map(|(_, a)| a.clone())
                .collect();
            if pos.len() < min {
                return Err(Usage(if min == 1 {
                    "missing an argument".into()
                } else {
                    format!("needs {min} arguments")
                }));
            }
            if pos.len() > max {
                return Err(Usage(format!("unexpected `{}`", pos[max])));
            }
            Ok(pos)
        }
    }
}

#[cfg(test)]
mod tests {
    #[cfg(any(feature = "tab-http", feature = "tab-notes", feature = "tab-cloud"))]
    use std::sync::Arc;

    #[cfg(any(feature = "tab-http", feature = "tab-notes", feature = "tab-cloud"))]
    use kludge_storage::KvStore;

    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[cfg(any(feature = "tab-http", feature = "tab-notes", feature = "tab-cloud"))]
    #[test]
    fn args_take_flags_values_and_positionals() {
        let mut a = Args::new(&s(&[
            "api/x",
            "--json",
            "--var",
            "A=1",
            "--var=B=2",
            "-n",
            "5",
            "--",
            "--raw",
        ]));
        let c = a.common().unwrap();
        assert_eq!((c.json, c.profile), (true, None));
        assert_eq!(a.values(&["--var"]).unwrap(), ["A=1", "B=2"]);
        assert_eq!(a.number(&["-n"], 20).unwrap(), 5);
        assert_eq!(a.positionals(1, 2).unwrap(), ["api/x", "--raw"]);
        let mut a = Args::new(&s(&["x", "--env", "qa"]));
        assert_eq!(a.common().unwrap().profile.as_deref(), Some("qa"));
        assert_eq!(
            Args::new(&s(&["x", "--bad"])).positionals(0, 9),
            Err(Usage("unknown flag `--bad`".into()))
        );
        assert!(Args::new(&s(&[])).positionals(1, 1).is_err());
        assert!(Args::new(&s(&["a", "b"])).positionals(0, 1).is_err());
        assert!(Args::new(&s(&["--profile"])).common().is_err());
        assert!(Args::new(&s(&["-n", "x"])).number(&["-n"], 1).is_err());
    }

    #[cfg(any(feature = "tab-http", feature = "tab-notes", feature = "tab-cloud"))]
    #[test]
    fn table_aligns_and_codes_follow_the_contract() {
        let t = table(&[
            vec!["GET".into(), "api/a".into(), "http://x".into()],
            vec!["DELETE".into(), "api/bb".into(), "".into()],
        ]);
        assert_eq!(t, "GET     api/a   http://x\nDELETE  api/bb\n");
        assert_eq!(Out::default().code(), EXIT_OK);
        assert_eq!(Out::failure("nope").code(), EXIT_FAILED);
        let u = Out::usage_error("kludge http ls [c]", "unknown flag `--x`");
        assert_eq!(u.code(), EXIT_USAGE);
        assert!(u.notes.join("\n").contains("kludge http ls [c]"));
        let d = Out::data(true, serde_json::json!([1]), "1\n".into());
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&d.stdout).unwrap()[0],
            1
        );
    }

    /// The output contract over every quick-access verb: each one's
    /// `--json` stdout parses as JSON (exit 0), and a usage error exits 2
    /// with that verb's help on stderr. One row per verb; later areas
    /// (notes, cloud, kg show) add theirs.
    #[cfg(feature = "tab-http")]
    #[test]
    fn every_verb_prints_json_and_a_usage_error_exits_2() {
        #[cfg(feature = "tab-notes")]
        {
            let fx = crate::notes_cmd::tests::Fixture::new();
            let rows: &[(&[&str], &[&str])] = &[
                (&["ls", "--json"], &["ls", "extra"]),
                (&["show", "Sourdough", "--json"], &["show"]),
                (&["search", "rye", "--json"], &["search", "--nope", "x"]),
                (
                    &["search", "rye", "--related", "--json"],
                    &["search", "rye", "-n", "many"],
                ),
                (&["daily", "--json"], &["daily", "x"]),
                (&["links", "Sourdough", "--json"], &["links"]),
            ];
            for (ok, bad) in rows {
                let out = fx.run(ok);
                assert_eq!(out.code(), EXIT_OK, "notes {ok:?}: {:?}", out.notes);
                serde_json::from_str::<serde_json::Value>(&out.stdout)
                    .unwrap_or_else(|e| panic!("notes {ok:?}: {e}: {}", out.stdout));
                let out = fx.run(bad);
                assert_eq!(out.code(), EXIT_USAGE, "notes {bad:?}: {:?}", out.notes);
                let usage = crate::notes_cmd::usage_of(bad[0]);
                let err = out.notes.join("\n");
                assert!(
                    err.contains(usage.lines().next().unwrap().trim()),
                    "notes {bad:?}: the verb's help on stderr: {err}"
                );
                assert!(out.stdout.is_empty(), "notes {bad:?}");
            }
        }
        let fx = crate::http_cmd::tests::Fixture::new();
        let env = fx.env();
        let run = |args: &[&str]| crate::http_cmd::run_verb(&env, &s(args));
        // A send first, so `history` has a row and `history show` an id.
        let sent = run(&["send", "api/users/list", "--json"]);
        assert_eq!(sent.code(), EXIT_OK, "{:?}", sent.notes);
        let id = sent.value["history_id"].to_string();
        let rows: &[(&[&str], &[&str])] = &[
            (&["ls", "--json"], &["ls", "a", "b"]),
            (&["show", "api/users/list", "--json"], &["show"]),
            (
                &["send", "api/users/list", "--json"],
                &["send", "--nope", "x"],
            ),
            (&["token", "api/admin/purge", "--json"], &["token"]),
            (
                &["token", "--preset", "JWT", "--json"],
                &["token", "api/admin/purge", "--preset", "JWT"],
            ),
            (&["presets", "--json"], &["presets", "x"]),
            (&["curl", "api/users/list", "--json"], &["curl", "a", "b"]),
            (
                &["code", "api/users/list", "--lang", "go", "--json"],
                &["code", "api/users/list", "--lang", "cobol"],
            ),
            (&["hurl", "api/users/list", "--json"], &["hurl"]),
            (&["history", "--json"], &["history", "-n", "many"]),
            (&["history", "show", &id, "--json"], &["history", "show"]),
            (&["providers", "--json"], &["providers", "a", "b"]),
            (
                &["providers", "show", "provider-001", "--json"],
                &["providers", "show"],
            ),
            (
                &[
                    "import",
                    "--curl",
                    "curl https://h.test/x",
                    "--dry-run",
                    "--json",
                ],
                &["import", "--curl"],
            ),
            (
                &[
                    "import",
                    "--curl",
                    "curl https://h.test/x",
                    "--collection",
                    "new",
                    "--folder",
                    "a/b",
                    "--name",
                    "x",
                    "--replace",
                    "--json",
                ],
                &[
                    "import",
                    "--curl",
                    "curl https://h.test/x",
                    "--collection",
                    "a/b",
                ],
            ),
            // 8.1: export, entries, entries delete.
            (
                &["export", "api", "--out", "api.json", "--json"],
                &["export", "api", "--json"],
            ),
            (&["entries", "api", "--json"], &["entries"]),
            (
                &["entries", "delete", "api", "n1", "--json"],
                &["entries", "delete", "api"],
            ),
            (
                &["show", "api/users/list", "--entry", "n2", "--json"],
                &["show", "api/users/list", "--entry", ""],
            ),
        ];
        for (col, name) in [("api", "n1"), ("api", "n2")] {
            let mut e = kludge_tab_http::entries::Entry::new(col, name);
            e.request = Some("api/users/list".into());
            kludge_tab_http::entries::save(&*fx.kv, e, false).unwrap();
        }
        for (ok, bad) in rows {
            let out = run(ok);
            assert_eq!(out.code(), EXIT_OK, "{ok:?}: {:?}", out.notes);
            serde_json::from_str::<serde_json::Value>(&out.stdout)
                .unwrap_or_else(|e| panic!("{ok:?}: {e}: {}", out.stdout));
            let out = run(bad);
            assert_eq!(out.code(), EXIT_USAGE, "{bad:?}: {:?}", out.notes);
            let err = out.notes.join("\n");
            let usage = crate::http_cmd::usage_of(bad[0]);
            assert!(
                err.contains(usage.lines().next().unwrap().trim()),
                "{bad:?}: the verb's help on stderr: {err}"
            );
            assert!(out.stdout.is_empty(), "{bad:?}");
        }
    }

    /// The same contract over the cloud verbs (`kl cloud <service>
    /// <verb>`), against the kludge-tab-cloud mocks and a fake Vault.
    #[cfg(feature = "tab-cloud")]
    #[test]
    fn every_cloud_verb_prints_json_and_a_usage_error_exits_2() {
        let fx = crate::cloud_cmd::quick::tests::Fixture::new();
        let env = fx.env();
        let run = |args: &[&str]| crate::cloud_cmd::quick::run_verb(&env, &s(args));
        let rows: &[(&[&str], &[&str])] = &[
            (&["s3", "ls", "--json"], &["s3", "ls", "a", "b"]),
            (
                &["s3", "ls", "logs/2024/", "--json"],
                &["s3", "ls", "--nope"],
            ),
            (
                &["s3", "get", "logs/readme.txt", "--json"],
                &["s3", "get", "logs"],
            ),
            (&["ddb", "ls", "--json"], &["ddb", "ls", "x"]),
            (
                &["ddb", "scan", "users", "-n", "2", "--json"],
                &["ddb", "scan", "users", "-n", "many"],
            ),
            (
                &[
                    "ddb",
                    "get",
                    "users",
                    r#"{"pk":"user#1","sk":"profile"}"#,
                    "--json",
                ],
                &["ddb", "get", "users", "not json"],
            ),
            (
                &["valkey", "keys", "user:*", "--conn", "cache1", "--json"],
                &["valkey", "keys", "a", "b"],
            ),
            (
                &["valkey", "get", "profile:1", "--conn", "cache1", "--json"],
                &["valkey", "get"],
            ),
            (&["vault", "ls", "--json"], &["vault", "ls", "--conn", "x"]),
            (&["login", "--json"], &["login", "a", "b"]),
            (
                &["login", "dev", "--vault", "--json"],
                &["login", "dev", "--profile", "qa"],
            ),
        ];
        for (ok, bad) in rows {
            let out = run(ok);
            assert_eq!(out.code(), EXIT_OK, "{ok:?}: {:?}", out.notes);
            serde_json::from_str::<serde_json::Value>(&out.stdout)
                .unwrap_or_else(|e| panic!("{ok:?}: {e}: {}", out.stdout));
            let out = run(bad);
            assert_eq!(out.code(), EXIT_USAGE, "{bad:?}: {:?}", out.notes);
            let err = out.notes.join("\n");
            let name = match bad[0] {
                "login" => "login".to_string(),
                svc => format!("{svc} {}", bad[1]),
            };
            let usage = crate::cloud_cmd::quick::usage_of(&name);
            assert!(
                err.contains(usage.lines().next().unwrap().trim()),
                "{bad:?}: the verb's help on stderr: {err}"
            );
            assert!(out.stdout.is_empty(), "{bad:?}");
        }
    }

    /// PROBE: quick access must be quick. Runs the release binary 20 times
    /// per command (one warm-up discarded) against a fixture store - 300
    /// HTTP requests, 500 notes and an indexed repo of 2,000 symbols -
    /// with its own `KLUDGE_DB_PATH`, `XDG_RUNTIME_DIR` and `HOME`, and
    /// prints median / p95 wall time and the peak RSS of one run.
    /// `cargo build --release -p kludge-core && cargo test --release -p
    /// kludge-core probe_cli_latency -- --ignored --nocapture`
    /// The contract over the `kg` verb that follows it (`show`, a core
    /// verb: this runs in the slim build too), over an indexed fixture.
    #[test]
    fn every_kg_verb_prints_json_and_a_usage_error_exits_2() {
        let (_root, db) = crate::kg_cmd::tests::indexed_fixture("contract-kg");
        let env = crate::kg_cmd::KgEnv::over(db.clone(), db);
        let run = |args: &[&str]| crate::kg_cmd::run_verb(&env, &s(args));
        let rows: &[(&[&str], &[&str])] = &[
            (&["show", "load_user", "--json"], &["show"]),
            (
                &["show", "users.py#load_user", "--notes", "--json"],
                &["show", "load_user", "--nope"],
            ),
            (&["show", "UserRepo.find", "--json"], &["show", "a", "b"]),
        ];
        for (ok, bad) in rows {
            let out = run(ok);
            assert_eq!(out.code(), EXIT_OK, "kg {ok:?}: {:?}", out.notes);
            serde_json::from_str::<serde_json::Value>(&out.stdout)
                .unwrap_or_else(|e| panic!("kg {ok:?}: {e}: {}", out.stdout));
            let out = run(bad);
            assert_eq!(out.code(), EXIT_USAGE, "kg {bad:?}: {:?}", out.notes);
            let err = out.notes.join("\n");
            let usage = crate::kg_cmd::usage_of(bad[0]);
            assert!(
                err.contains(usage.lines().next().unwrap().trim()),
                "kg {bad:?}: the verb's help on stderr: {err}"
            );
            assert!(out.stdout.is_empty(), "kg {bad:?}");
        }
    }

    /// The contract over `kludge slm dataset | eval | bench` (core verbs),
    /// over a temp repo and the tiny fixture model: JSON on stdout, a
    /// usage error exits 2 with the verb's help on stderr. `bench` is
    /// parsed only (it measures a real model; `slm_cmd::bench`).
    #[test]
    fn every_slm_verb_prints_json_and_a_usage_error_exits_2() {
        use crate::slm_cmd::tests::{Repo, env_over, s, temp};
        let Some(mut r) = Repo::new("contract-slm") else {
            return;
        };
        r.commit(&[("README.md", "x\n")], "initial import of the tool", "me@example.invalid");
        r.commit(&[("a.rs", "fn a() {}\n")], "add the first function", "me@example.invalid");
        let dir = temp("contract-slm-dir");
        let rt = tokio::runtime::Runtime::new().unwrap();
        #[cfg(feature = "bundled-llm")]
        let agents = crate::slm_cmd::tests::two_local_agents(&dir);
        #[cfg(not(feature = "bundled-llm"))]
        let agents = String::new();
        let env = env_over(&dir, rt.handle().clone(), &agents);
        crate::slm_cmd::configure_local(&env.config);
        let repo = r.dir.display().to_string();
        let mut rows: Vec<(Vec<String>, Vec<String>)> = vec![
            (
                s(&["dataset", "--repo", &repo, "--json"]),
                s(&["dataset", "--holdout", "3"]),
            ),
            (
                s(&["dataset", "--repo", &repo, "--holdout", "1", "--json"]),
                s(&["bench"]),
            ),
            (
                s(&["dataset", "--set", "chat", "--n", "20", "--json"]),
                s(&["dataset", "--set", "chat", "--n", "many"]),
            ),
            (
                s(&["recall", "--set", "dev", "--keys", "2", "--json"]),
                s(&["recall", "--set", "poems"]),
            ),
        ];
        if cfg!(feature = "bundled-llm") {
            rows.push((
                s(&["eval", "--set", "commits", "--repo", &repo, "--n", "1", "--agent", "alpha", "--no-rate", "--json"]),
                s(&["eval", "--set", "commits"]),
            ));
        }
        for (ok, bad) in &rows {
            let mut inp = std::io::Cursor::new(Vec::<u8>::new());
            let mut display = Vec::new();
            let mut io = crate::slm_cmd::Io {
                input: &mut inp,
                display: &mut display,
            };
            let out = crate::slm_cmd::run_verb(&env, ok, &mut io);
            assert_eq!(out.code(), EXIT_OK, "slm {ok:?}: {:?}", out.notes);
            serde_json::from_str::<serde_json::Value>(&out.stdout)
                .unwrap_or_else(|e| panic!("slm {ok:?}: {e}: {}", out.stdout));
            let out = crate::slm_cmd::run_verb(&env, bad, &mut io);
            assert_eq!(out.code(), EXIT_USAGE, "slm {bad:?}: {:?}", out.notes);
            let err = out.notes.join("\n");
            let usage = crate::slm_cmd::usage_of(&bad[0]);
            assert!(
                err.contains(usage.lines().next().unwrap().trim()),
                "slm {bad:?}: the verb's help on stderr: {err}"
            );
            assert!(out.stdout.is_empty(), "slm {bad:?}");
        }
    }

    /// The contract over `kludge profile show | set | unset` (core verbs:
    /// this runs in the slim build too), over the profile fixture.
    #[test]
    fn every_profile_verb_prints_json_and_a_usage_error_exits_2() {
        use crate::profile_cmd::tests::{fixture, verb};
        let (store, _kv, dir) = fixture("contract-profile");
        let rows: &[(&[&str], &[&str])] = &[
            (&["show", "dev", "--json"], &["show"]),
            (
                &["show", "dev", "--env", "--reveal", "--json"],
                &["show", "dev", "--nope"],
            ),
            (&["set", "dev", "API_KEY", "--json"], &["set", "dev"]),
            (
                &["set", "dev", "NEW_KEY", "--env", "--secret", "--json"],
                &["set", "dev", "K", "--secret", "--plain"],
            ),
            (&["unset", "dev", "NEW_KEY", "--json"], &["unset", "dev"]),
        ];
        for (ok, bad) in rows {
            let out = verb(&store, ok, "v\n");
            assert_eq!(out.code(), EXIT_OK, "profile {ok:?}: {:?}", out.notes);
            serde_json::from_str::<serde_json::Value>(&out.stdout)
                .unwrap_or_else(|e| panic!("profile {ok:?}: {e}: {}", out.stdout));
            let out = verb(&store, bad, "v\n");
            assert_eq!(out.code(), EXIT_USAGE, "profile {bad:?}: {:?}", out.notes);
            let err = out.notes.join("\n");
            let usage = crate::profile_cmd::usage_of(bad[0]);
            assert!(
                err.contains(usage.lines().next().unwrap().trim()),
                "profile {bad:?}: the verb's help on stderr: {err}"
            );
            assert!(out.stdout.is_empty(), "profile {bad:?}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(any(feature = "tab-http", feature = "tab-notes", feature = "tab-cloud"))]
    #[test]
    #[ignore]
    fn probe_cli_latency() {
        // 7.0: a release binary keys the store from the Keychain only (it
        // ignores KLUDGE_TEST_DB_KEY), and a test never reaches the
        // Keychain - so the probe runs a debug binary on the test key
        // unless KLUDGE_PROBE_BIN names one (a release one then needs the
        // owner's Keychain item for this scratch account: run by hand).
        let Some(bin) = std::env::var_os("KLUDGE_PROBE_BIN").map(std::path::PathBuf::from) else {
            println!(
                "skipped: set KLUDGE_PROBE_BIN=target/debug/kludge (the test key); a release \
                 binary needs a Keychain item for the scratch account"
            );
            return;
        };
        let bin = bin.canonicalize().expect("KLUDGE_PROBE_BIN exists");
        let dir = std::env::temp_dir().join(format!("kludge-probe-cli-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("run")).unwrap();
        let kl = dir.join("kl");
        std::os::unix::fs::symlink(&bin, &kl).unwrap();
        let db = dir.join("kludge.db");
        {
            let store = Arc::new(kludge_storage::SqliteStore::open(&db).unwrap());
            #[cfg(feature = "tab-notes")]
            fixture_notes(&store);
            let kv: Arc<dyn KvStore> = store.clone();
            fixture_store(&kv);
            fixture_repo(&dir.join("repo"), store);
        }
        // (label, program, args, target median ms; 0 = the baseline).
        let rows: Vec<(&str, &std::path::Path, Vec<&str>, u128)> = vec![
            ("kludge --version", &bin, vec!["--version"], 0),
            ("kl http ls", &kl, vec!["http", "ls"], 60),
            ("kl notes ls", &kl, vec!["notes", "ls"], 60),
            ("kl notes show", &kl, vec!["notes", "show", "note 250"], 60),
            ("kl kg symbol", &kl, vec!["kg", "symbol", "func_050_07"], 80),
            ("kl kg show", &kl, vec!["kg", "show", "func_050_07"], 80),
            (
                "__complete http send a",
                &bin,
                vec!["__complete", "http", "send", "a"],
                50,
            ),
            (
                "__complete http send c",
                &bin,
                vec!["__complete", "http", "send", "col3/"],
                50,
            ),
            (
                "__complete notes show",
                &bin,
                vec!["__complete", "notes", "show", "note 2"],
                50,
            ),
            (
                "__complete kg show",
                &bin,
                vec!["__complete", "kg", "show", "func_05"],
                50,
            ),
        ];
        println!(
            "{:<24} {:>8} {:>8} {:>10} {:>7}",
            "command", "median", "p95", "peak RSS", "target"
        );
        for (label, prog, args, target) in rows {
            let mut times = Vec::new();
            let mut rss = 0i64;
            for i in 0..21 {
                let (ms, peak) = timed_run(prog, &args, &dir, &db);
                if i > 0 {
                    times.push(ms);
                    rss = rss.max(peak);
                }
            }
            times.sort_unstable();
            let med = times[times.len() / 2];
            let p95 = times[(times.len() * 95).div_ceil(100) - 1];
            let tgt = if target == 0 {
                "base".to_string()
            } else {
                format!("<{target}")
            };
            println!(
                "{label:<24} {:>6.1}ms {:>6.1}ms {:>8.1}MB {tgt:>7}",
                med as f64 / 1000.0,
                p95 as f64 / 1000.0,
                rss as f64 / (1024.0 * 1024.0),
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The probe's indexed repo: 100 Python files of 20 functions each
    /// (2,000 symbols, `func_000_00` .. `func_099_19`) at `root`, indexed
    /// into `store` with the hash embedder.
    #[cfg(any(feature = "tab-http", feature = "tab-notes", feature = "tab-cloud"))]
    fn fixture_repo(root: &std::path::Path, store: Arc<kludge_storage::SqliteStore>) {
        std::fs::create_dir_all(root).unwrap();
        for f in 0..100 {
            let mut text = String::from("import os\n\n");
            for i in 0..20 {
                text.push_str(&format!(
                    "\ndef func_{f:03}_{i:02}(a, b):\n    \"\"\"Add {i} to a.\"\"\"\n    c = a + b + {i}\n    return os.path.join(str(c), \"x\")\n\n"
                ));
            }
            std::fs::write(root.join(format!("mod_{f:03}.py")), text).unwrap();
        }
        let root = kludge_agents::index::canonical_root(root);
        let ix = kludge_kg::Index::new(
            store.clone(),
            store,
            Arc::new(kludge_kg::HashEmbedder),
            kludge_config::CoderIndexConfig::default(),
        );
        let runs = crate::kg_cmd::run_index(&ix, &[root], false).unwrap();
        let st = runs[0].1.as_ref().unwrap();
        assert!(st.symbols >= 2000, "{st:?}");
    }

    /// The probe's store: the seeded profiles and 300 HTTP requests (6
    /// collections x 5 folders x 10).
    #[cfg(any(feature = "tab-http", feature = "tab-notes", feature = "tab-cloud"))]
    fn fixture_store(kv: &Arc<dyn KvStore>) {
        kludge_storage::EnvStore::new(kv.clone())
            .seed_defaults()
            .unwrap();
        #[cfg(feature = "tab-http")]
        for c in 0..6 {
            let mut col = kludge_tab_http::Collection {
                name: format!("col{c}"),
                ..kludge_tab_http::Collection::default()
            };
            for f in 0..5 {
                for r in 0..10 {
                    col.requests.push(kludge_tab_http::SavedRequest {
                        name: format!("req{r}"),
                        method: "GET".into(),
                        url: format!("{{{{BASE}}}}/c{c}/f{f}/r{r}"),
                        folder: format!("folder{f}"),
                        ..kludge_tab_http::SavedRequest::default()
                    });
                }
            }
            col.normalize();
            kv.put(
                "http/collections",
                col.name.as_bytes(),
                &serde_json::to_vec(&col).unwrap(),
            )
            .unwrap();
        }
    }

    /// The probe's 500 notes (`note 000` .. `note 499`, about 1 KB of
    /// markdown each, 16-d embeddings - the store never re-embeds on read).
    #[cfg(feature = "tab-notes")]
    fn fixture_notes(store: &kludge_storage::SqliteStore) {
        use kludge_storage::VectorStore;
        let rows: Vec<kludge_storage::VectorRow> = (0..500)
            .map(|i| {
                let mut body = format!("## Context {i}\n\n");
                for l in 0..12 {
                    body.push_str(&format!(
                        "- item {l}: some words about note {i}, see [[note {:03}]]\n",
                        (i + l) % 500
                    ));
                }
                kludge_storage::VectorRow {
                    id: format!("{i:016x}"),
                    embedding: (0..16).map(|d| ((i * 16 + d) % 97) as f32 + 1.0).collect(),
                    payload: serde_json::json!({
                        "title": format!("note {i:03}"),
                        "body_md": body,
                        "tags": ["probe"],
                        "category": format!("area{}", i % 7),
                        "created_at": 1_790_000_000 + i,
                        "updated_at": 1_790_000_000 + i,
                    }),
                }
            })
            .collect();
        store.upsert(kludge_storage::NOTES_TABLE, &rows).unwrap();
    }

    /// One run of `prog args` in `dir` against `db`: (wall time in
    /// microseconds, peak RSS in bytes - `wait4`'s, this child only).
    #[cfg(any(feature = "tab-http", feature = "tab-notes", feature = "tab-cloud"))]
    fn timed_run(
        prog: &std::path::Path,
        args: &[&str],
        dir: &std::path::Path,
        db: &std::path::Path,
    ) -> (u128, i64) {
        use std::process::{Command, Stdio};
        let start = std::time::Instant::now();
        let child = Command::new(prog)
            .args(args)
            .current_dir(dir)
            .env("KLUDGE_DB_PATH", db)
            .env("XDG_RUNTIME_DIR", dir.join("run"))
            .env("HOME", dir)
            .env_remove(kludge_storage::recovery::RECOVERY_PUB_ENV)
            .env(
                kludge_storage::key::TEST_KEY_ENV,
                kludge_storage::key::TEST_DB_KEY_HEX,
            )
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut status = 0;
        // SAFETY: an all-zero `rusage` is a valid value for `wait4` to fill.
        let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
        // SAFETY: `child.id()` is our own child, not yet waited for.
        let pid = unsafe { libc::wait4(child.id() as i32, &mut status, 0, &mut usage) };
        let us = start.elapsed().as_micros();
        assert!(pid > 0 && status == 0, "{prog:?} {args:?}: status {status}");
        // macOS reports bytes, Linux kilobytes.
        let rss = if cfg!(target_os = "macos") {
            usage.ru_maxrss
        } else {
            usage.ru_maxrss * 1024
        };
        (us, rss)
    }
}
