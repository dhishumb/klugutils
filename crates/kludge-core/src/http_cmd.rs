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
//! `kludge profile import` does.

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
            let result = import(rt, &path, link);
            if let Some(t) = temp {
                let _ = std::fs::remove_file(t);
            }
            result
        }
        Some(other) => {
            print_help();
            Err(eyre!("http: unknown subcommand `{other}` - see above"))
        }
    }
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
fn import(
    rt: tokio::runtime::Handle,
    path: &std::path::Path,
    link: bool,
) -> color_eyre::Result<()> {
    let (summary, lines, via) = if crate::server::server_running() {
        let (s, l) = crate::client::http_import(path, link)?;
        (s, l, " (through the running server)")
    } else {
        let cli = crate::config_cmd::open_store(rt)?;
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
                 existing keys kept), a Postman v2.1 export (.json) or an OpenAPI 3\n      \
                 file (YAML or JSON). --link keeps a Bruno folder linked: R in the\n      \
                 HTTP sidebar re-reads it ([http] watch_linked = true watches it).\n      \
                 --curl adds one request (the command, or - for stdin) to the\n      \
                 `curl` collection; a file holding a curl command works too.\n\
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
}
