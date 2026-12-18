//! The project folder is the user's: onboarding and every read leave it
//! exactly as it was, and `issei env diff` says where each value of a
//! launch's environment comes from.

use crate::common::*;

/// The standing promise (CLAUDE.md: "The store is the only persistent
/// state"; the user: "import never writes .env or .vscode"): onboarding
/// a project, reading its gitops again, and every read verb write
/// nothing into the project folder or the gitops folder.
#[test]
fn onboarding_and_reading_write_nothing_into_the_project() {
    let h = Home::new("env-no-writes");
    let acme = Acme::files_only(&h, Behaves::Serves, Behaves::Serves);
    let before = acme.files();
    let ops_before = klug_scenario::scratch::tree(&acme.ops);

    acme.onboard(&h);
    for args in [
        &["refresh", "acme"][..],
        &["list", "--json"],
        &["env", "show", "acme"],
        &["dbenv", "acme"],
        &["env", "diff", "acme"],
        &["master"],
        &["lint"],
    ] {
        let _ = h.issei(args);
    }
    // Onboarding again (the TUI's `o`) changes the answers, not the folder.
    acme.onboard(&h);
    assert_eq!(acme.files(), before, "the project's files");
    assert_eq!(acme.dotenv(), DOTENV);
    assert_eq!(klug_scenario::scratch::tree(&acme.ops), ops_before);
    h.finish();
}

/// A debug launch writes the project's `.vscode/launch.json` (the attach
/// entries an editor reads) and leaves it there after the run. Known and
/// deliberately unfixed for now: it is the one file issei writes into a
/// project and keeps. This scenario pins that it is the only one.
#[test]
fn a_debug_launch_leaves_only_vscode_launch_json() {
    let h = Home::new("env-debug-vscode");
    let acme = Acme::new(&h);
    let before = acme.files();
    let mut l = h.launch(&["acme", "--mode", "debug", "--apps", "api"]);
    let ready = l.wait_type("debug_ready");
    assert_eq!(ready["app"], "api");
    l.wait_type("all_up");
    let spawned = l.spawned();
    assert_eq!(l.term(), Some(0));
    groups_gone(&spawned);
    let mut expected = before.clone();
    expected.extend([".vscode/".to_string(), ".vscode/launch.json".to_string()]);
    expected.sort();
    assert_eq!(acme.files(), expected);
    let lj = std::fs::read_to_string(acme.root.join(".vscode/launch.json")).unwrap();
    assert!(lj.contains("issei: api (local)"), "{lj}");
    assert!(!lj.contains(TOKEN) && !lj.contains(PASSWORD), "{lj}");
    drop(l);
    h.finish();
}

/// `issei env diff` (7.3.0): each key a launch adds or changes, with its
/// source - the gitops env, the project's `.env`, issei's port and venv
/// - the secrets masked.
#[test]
fn env_diff_names_each_value_s_source_and_masks_the_secrets() {
    let h = Home::new("env-diff");
    let acme = Acme::new(&h);
    // `  + KEY=value  [source]`, one line per key.
    let line_of = |out: &str, key: &str| -> Option<String> {
        out.lines()
            .find(|l| {
                let t = l
                    .trim_start()
                    .trim_start_matches(['+', '~', '-', '='])
                    .trim_start();
                t.starts_with(&format!("{key}=")) || t.starts_with(&format!("{key}:"))
            })
            .map(str::to_string)
    };
    let out = h.ok(&["env", "diff", "acme", "--app", "api"]);
    let line =
        |key: &str| line_of(&out, key).unwrap_or_else(|| panic!("no line for {key} in:\n{out}"));
    // `local` is derived from the dev env (dit).
    assert_eq!(
        line("DB_HOST").trim(),
        "+ DB_HOST=db.dit.example.test  [imported: derived]"
    );
    assert_eq!(
        line("API_TOKEN").trim(),
        "+ API_TOKEN=********  [imported: .env]"
    );
    assert_eq!(
        line("LOG_LEVEL").trim(),
        "+ LOG_LEVEL=debug  [imported: .env]"
    );
    assert_eq!(
        line("PORT").trim(),
        format!("+ PORT={}  [issei: port]", acme.api_port)
    );
    let venv = line("VIRTUAL_ENV");
    assert!(
        venv.contains("api/.venv") && venv.ends_with("[issei: venv]"),
        "{venv}"
    );
    assert!(!out.contains(TOKEN) && !out.contains(PASSWORD));

    // Another env: gitops's own value, and the secrets the `.env` only
    // fills for the lower envs are not there at all.
    let xq1 = h.ok(&["env", "diff", "acme", "--app", "api", "--env", "xq1"]);
    assert_eq!(
        line_of(&xq1, "DB_HOST").as_deref().map(str::trim),
        Some("+ DB_HOST=db.xq1.example.test  [imported: gitops]"),
        "{xq1}"
    );
    assert_eq!(line_of(&xq1, "API_TOKEN"), None, "{xq1}");

    // The same as JSON: one row per key, `secret` set, the value masked.
    let json: serde_json::Value =
        serde_json::from_str(&h.ok(&["env", "diff", "acme", "--app", "api", "--json"])).unwrap();
    let row = json
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["key"] == "DB_PASSWORD")
        .expect("DB_PASSWORD's row");
    assert_eq!(row["secret"], true);
    assert!(!row.to_string().contains(PASSWORD), "{row}");
    h.finish();
}
