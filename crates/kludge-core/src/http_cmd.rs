//! `kludge http import <path> [--link]` - a collection into the HTTP
//! tab's store from the command line: a Bruno folder (`bruno.json`), a
//! Postman v2.1 export or an OpenAPI 3 file (YAML or JSON), detected by
//! content. `--link` keeps a Bruno folder linked (`R` in the sidebar
//! re-reads it; `[http] watch_linked` watches it). `--curl '<command>'`
//! (or `--curl -` for stdin, or a file holding one) adds one request to
//! the `curl` collection: the command goes through a temp file so the
//! server path is the same one.
//!
//! With a server running the import goes through it
//! (`ClientMsg::HttpImport`), so every session's HTTP tab re-reads its
//! collections; otherwise it writes the store directly, after the
//! server's first-start work (profile seeding and migration), exactly as
//! `kludge profile import` does. Insomnia v4 exports and HAR 1.2 files
//! import the same way.
//!
//! `kludge http run <collection[/folder]> [--data f] [--env p] [--report
//! out.xml|out.json] [--iterations n] [--delay ms] [--bail]` runs a
//! collection or folder headless - the HTTP tab's runner
//! (`kludge_tab_http::run_headless`): scripts, checks, iterations, the
//! data file's rows as `{{vars}}`, bail - prints a line per step, writes
//! the report (JUnit XML, or JSON for `.json`) and exits 1 when a step
//! failed. It reads the store directly (no cookie, profile or history
//! write; a token preset's token goes to the shared `http/oauth_tokens`
//! cache, as on any send - SQLite's busy timeout orders that write with a
//! running server's), so it works with or without a server.

use std::path::PathBuf;
use std::sync::Arc;

use color_eyre::eyre::eyre;
use kludge_storage::{EnvStore, KvStore};

/// Run `kludge http <args>`.
pub fn run(rt: tokio::runtime::Handle, args: &[String]) -> color_eyre::Result<()> {
    match args.first().map(String::as_str) {
        None | Some("--help") | Some("-h") | Some("help") => {
            print_help();
            Ok(())
        }
        Some("import") => {
            let (path, link, temp) = match curl_arg(&args[1..])? {
                Some(cmd) => {
                    let p = std::env::temp_dir()
                        .join(format!("kludge-curl-{}.curl", std::process::id()));
                    std::fs::write(&p, cmd)?;
                    (p.clone(), false, Some(p))
                }
                None => {
                    let (p, l) = parse_import(&args[1..])?;
                    (p, l, None)
                }
            };
            let result = import(&path, link);
            if let Some(t) = temp {
                let _ = std::fs::remove_file(t);
            }
            result
        }
        Some("run") => {
            let (mut opts, report) = parse_run(&args[1..])?;
            let cli = crate::config_cmd::open_store()?;
            // The providers collection's shared variable, when its copy is
            // empty (`[http.providers] security_context`).
            let snap = crate::config_hub::load_snapshot(
                &cli.store,
                &crate::config_hub::Overrides::from_env(),
            );
            opts.providers = Some(snap.config.http.providers.clone());
            let code = execute_run(cli.kv.clone(), rt, &opts, report.as_deref())?;
            if code != 0 {
                std::process::exit(code);
            }
            Ok(())
        }
        Some(other) => {
            print_help();
            Err(eyre!("http: unknown subcommand `{other}` - see above"))
        }
    }
}

/// `<target> [--data f] [--env p] [--report out] [--iterations n]
/// [--delay ms] [--bail]`; paths stay relative to this process's cwd.
fn parse_run(
    args: &[String],
) -> color_eyre::Result<(kludge_tab_http::HeadlessRun, Option<PathBuf>)> {
    let mut opts = kludge_tab_http::HeadlessRun {
        cwd: std::env::current_dir()?,
        iterations: 1,
        ..kludge_tab_http::HeadlessRun::default()
    };
    let mut report = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut value = |flag: &str| {
            it.next()
                .cloned()
                .ok_or_else(|| eyre!("http run: {flag} needs a value"))
        };
        match a.as_str() {
            "--data" => opts.data = Some(PathBuf::from(value("--data")?)),
            "--env" | "--profile" => opts.profile = value("--env")?,
            "--report" => report = Some(opts.cwd.join(value("--report")?)),
            "--iterations" | "-n" => {
                let v = value("--iterations")?;
                opts.iterations = v
                    .parse()
                    .ok()
                    .filter(|n| *n >= 1)
                    .ok_or_else(|| eyre!("http run: --iterations `{v}`: a number >= 1"))?;
            }
            "--delay" => {
                let v = value("--delay")?;
                opts.delay_ms = v
                    .parse()
                    .map_err(|_| eyre!("http run: --delay `{v}`: milliseconds"))?;
            }
            "--bail" => opts.bail = true,
            s if s.starts_with('-') => return Err(eyre!("http run: unknown flag `{s}`")),
            s if opts.target.is_empty() => opts.target = s.to_string(),
            s => return Err(eyre!("http run: one collection or folder (also got `{s}`)")),
        }
    }
    if opts.target.is_empty() {
        return Err(eyre!("http run: needs a collection (or collection/folder)"));
    }
    Ok((opts, report))
}

/// Run `opts` against `kv`, print the steps, write `report`; the exit
/// code (0 = every step passed).
fn execute_run(
    kv: Arc<dyn KvStore>,
    rt: tokio::runtime::Handle,
    opts: &kludge_tab_http::HeadlessRun,
    report: Option<&std::path::Path>,
) -> color_eyre::Result<i32> {
    let out = kludge_tab_http::run_headless(kv, rt, opts).map_err(|e| eyre!("http run: {e}"))?;
    print!("{}", out.text());
    if let Some(path) = report {
        std::fs::write(path, out.report_for(path))
            .map_err(|e| eyre!("http run: report {}: {e}", path.display()))?;
        eprintln!("report: {}", path.display());
    }
    Ok(out.exit_code())
}

/// `--curl <command>` / `--curl -` (stdin): the command.
fn curl_arg(args: &[String]) -> color_eyre::Result<Option<String>> {
    let Some(i) = args.iter().position(|a| a == "--curl") else {
        return Ok(None);
    };
    if args.len() != 2 {
        return Err(eyre!(
            "http import --curl takes one argument: the command (or -)"
        ));
    }
    let cmd = args.get(i + 1).cloned().unwrap_or_default();
    let cmd = if cmd == "-" {
        std::io::read_to_string(std::io::stdin())?
    } else {
        cmd
    };
    let cmd = cmd.trim().to_string();
    if !cmd.trim_start_matches("$ ").starts_with("curl") {
        return Err(eyre!("http import --curl: the command starts with `curl`"));
    }
    Ok(Some(cmd))
}

/// Import `path` through the running server, else into the store here.
fn import(path: &std::path::Path, link: bool) -> color_eyre::Result<()> {
    let (summary, lines, via) = if crate::server::server_running() {
        let (s, l) = crate::client::http_import(path, link)?;
        (s, l, " (through the running server)")
    } else {
        let cli = crate::config_cmd::open_store()?;
        let kv: Arc<dyn KvStore> = cli.kv.clone();
        for line in EnvStore::new(kv.clone()).prepare() {
            eprintln!("kludge: {line}");
        }
        let rep = kludge_tab_http::import::import_into_store(&kv, path, link)
            .map_err(|e| eyre!("http import: {e}"))?;
        (rep.summary(), rep.lines, "")
    };
    eprintln!("{summary}{via}");
    for l in lines {
        eprintln!("  {l}");
    }
    Ok(())
}

/// `<path> [--link]`, the path made absolute against this process's cwd
/// (the server's is not the user's).
fn parse_import(args: &[String]) -> color_eyre::Result<(PathBuf, bool)> {
    let mut path = None;
    let mut link = false;
    for a in args {
        match a.as_str() {
            "--link" => link = true,
            s if s.starts_with('-') => return Err(eyre!("http import: unknown flag `{s}`")),
            s if path.is_none() => path = Some(PathBuf::from(s)),
            s => return Err(eyre!("http import: one path only (also got `{s}`)")),
        }
    }
    let path = path.ok_or_else(|| eyre!("http import: needs a path"))?;
    let path = if path.is_absolute() {
        path
    } else {
        std::env::current_dir()?.join(path)
    };
    if !path.exists() {
        return Err(eyre!("http import: {} does not exist", path.display()));
    }
    Ok((path, link))
}

fn print_help() {
    eprintln!(
        "kludge http - the HTTP tab's collections from the command line\n\
         \n\
         USAGE:\n  \
             kludge http import <path> [--link]\n  \
             kludge http import --curl '<curl command>' | --curl -\n      \
                 Import a collection: a Bruno folder (with bruno.json; its\n      \
                 environments/*.bru go into the same-named profiles' [http] part,\n      \
                 existing keys kept), a Postman v2.1 export (.json), an OpenAPI 3\n      \
                 file (YAML or JSON), an Insomnia v4 export or a HAR 1.2 file.\n      \
                 --link keeps a Bruno folder linked: R in the HTTP sidebar\n      \
                 re-reads it ([http] watch_linked = true watches it).\n      \
                 --curl adds one request (the command, or - for stdin) to the\n      \
                 `curl` collection; a file holding a curl command works too.\n  \
             kludge http run <collection[/folder]> [--data rows.csv|rows.json]\n      \
                 [--env <profile>] [--report out.xml|out.json] [--iterations n]\n      \
                 [--delay ms] [--bail]\n      \
                 Run every request in it, in tree order, as the tab's runner does\n      \
                 (scripts, checks; a data file's rows as {{column}} vars, one per\n      \
                 iteration). Prints a line per step, writes the report (JUnit XML,\n      \
                 or JSON for .json) and exits 1 when a step failed. Read-only.\n\
         \n\
         With a server running, the import saves through it and every session's\n\
         HTTP tab re-reads its collections."
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn import_args_parse() {
        let dir = std::env::temp_dir();
        let d = dir.to_string_lossy().into_owned();
        let (p, link) = parse_import(&[d.clone(), "--link".into()]).unwrap();
        assert_eq!((p, link), (dir.clone(), true));
        let (_, link) = parse_import(std::slice::from_ref(&d)).unwrap();
        assert!(!link);
        assert!(parse_import(&[]).is_err());
        assert!(parse_import(&[d.clone(), "--bad".into()]).is_err());
        assert!(parse_import(&[d.clone(), d]).is_err());
        assert!(parse_import(&["/no/such/kludge/path".into()]).is_err());
        assert_eq!(curl_arg(&["/tmp".into()]).unwrap(), None);
        assert_eq!(
            curl_arg(&["--curl".into(), "curl https://x.invalid".into()]).unwrap(),
            Some("curl https://x.invalid".into())
        );
        assert!(curl_arg(&["--curl".into(), "wget x".into()]).is_err());
        assert!(curl_arg(&["--curl".into()]).is_err());
    }

    fn args(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn run_args_parse() {
        let (o, report) = parse_run(&args(&[
            "api/users",
            "--data",
            "rows.csv",
            "--env",
            "qa",
            "--report",
            "out.xml",
            "--iterations",
            "3",
            "--delay",
            "50",
            "--bail",
        ]))
        .unwrap();
        assert_eq!(o.target, "api/users");
        assert_eq!(o.data.as_deref(), Some(std::path::Path::new("rows.csv")));
        assert_eq!(
            (o.profile.as_str(), o.iterations, o.delay_ms, o.bail),
            ("qa", 3, 50, true)
        );
        assert!(report.unwrap().ends_with("out.xml"));
        let (o, report) = parse_run(&args(&["api"])).unwrap();
        assert_eq!((o.iterations, o.bail, report), (1, false, None));
        assert!(parse_run(&args(&[])).is_err());
        assert!(parse_run(&args(&["a", "b"])).is_err());
        assert!(parse_run(&args(&["a", "--iterations", "0"])).is_err());
        assert!(parse_run(&args(&["a", "--delay"])).is_err());
        assert!(parse_run(&args(&["a", "--nope"])).is_err());
    }

    /// The exit code: 0 when every step passed, 1 when one failed; the
    /// report file written. A loopback server, a store in a temp dir.
    #[test]
    fn run_exit_code_and_report() {
        use std::io::{BufRead, BufReader, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for conn in listener.incoming() {
                let Ok(mut s) = conn else { break };
                let mut line = String::new();
                let mut r = BufReader::new(s.try_clone().unwrap());
                let _ = r.read_line(&mut line);
                loop {
                    let mut h = String::new();
                    if r.read_line(&mut h).unwrap_or(0) == 0 || h.trim().is_empty() {
                        break;
                    }
                }
                let code = if line.contains("/bad") { 500 } else { 200 };
                let _ = write!(
                    s,
                    "HTTP/1.1 {code} X\r\ncontent-length: 2\r\nconnection: close\r\n\r\nok"
                );
            }
        });
        let rt = crate::app::test_support::runtime();
        let dir = std::env::temp_dir().join(format!("kludge-http-run-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = kludge_storage::SqliteStore::open(dir.join("kludge.db")).unwrap();
        let kv: Arc<dyn KvStore> = Arc::new(db);
        EnvStore::new(kv.clone()).seed_defaults().unwrap();
        let req = |name: &str, path: &str| kludge_tab_http::SavedRequest {
            name: name.into(),
            method: "GET".into(),
            url: format!("http://127.0.0.1:{port}{path}"),
            timeout_ms: 10_000,
            follow_redirects: true,
            max_redirects: 10,
            folder: if path == "/bad" {
                "broken".into()
            } else {
                String::new()
            },
            ..kludge_tab_http::SavedRequest::default()
        };
        let mut c = kludge_tab_http::Collection {
            name: "smoke".into(),
            requests: vec![req("ok", "/ok"), req("bad", "/bad")],
            ..kludge_tab_http::Collection::default()
        };
        c.normalize();
        kv.put(
            "http/collections",
            b"smoke",
            &serde_json::to_vec(&c).unwrap(),
        )
        .unwrap();
        let mut opts = kludge_tab_http::HeadlessRun {
            target: "smoke".into(),
            iterations: 1,
            cwd: dir.clone(),
            ..kludge_tab_http::HeadlessRun::default()
        };
        let report = dir.join("out.xml");
        assert_eq!(
            execute_run(kv.clone(), rt.clone(), &opts, Some(&report)).unwrap(),
            1
        );
        let xml = std::fs::read_to_string(&report).unwrap();
        assert!(xml.contains("tests=\"2\" failures=\"1\""), "{xml}");
        opts.target = "smoke/broken".into();
        assert_eq!(execute_run(kv.clone(), rt.clone(), &opts, None).unwrap(), 1);
        // Only the passing request: 0.
        let mut c2 = c.clone();
        c2.name = "green".into();
        c2.requests.retain(|r| r.name == "ok");
        kv.put(
            "http/collections",
            b"green",
            &serde_json::to_vec(&c2).unwrap(),
        )
        .unwrap();
        opts.target = "green".into();
        let json = dir.join("out.json");
        assert_eq!(
            execute_run(kv.clone(), rt.clone(), &opts, Some(&json)).unwrap(),
            0
        );
        let v: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&json).unwrap()).unwrap();
        assert_eq!(v["passed"], 1);
        opts.target = "nope".into();
        assert!(execute_run(kv, rt, &opts, None).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
