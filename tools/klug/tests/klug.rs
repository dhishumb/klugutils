//! klug against the fixture in tests/common (fake tenants a, b, c).

mod common;

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

use common::*;
use klug::registry::{self, Registry};

// ---------------------------------------------------------------- status

#[test]
fn status_not_installed_by_klug_outside_and_changed() {
    let f = Fixture::new();
    assert_eq!(f.state("a"), ("never".to_string(), None));

    f.ok(&["install", "a"]);
    assert_eq!(f.state("a"), ("ok".to_string(), Some(false)));

    f.outside("b", "2.0.0");
    assert_eq!(f.state("b"), ("outside".to_string(), None));

    // Replaced outside klug with a different build: outside again.
    f.outside("a", "1.0.0");
    assert_eq!(f.state("a").0, "outside");

    let g = Fixture::new();
    g.ok(&["install", "a"]);
    write(&g.product("a").join("README"), "changed\n");
    g.commit("change a");
    assert_eq!(g.state("a"), ("ok".to_string(), Some(true)));
    let text = g.ok(&["status"]);
    assert!(text.lines().next().unwrap().starts_with("tenant"));
    assert!(text.contains("a        yes       1.0.0      v1.0.0    yes      ok"));
}

// ---------------------------------------------------------------- plan

#[test]
fn plan_only_changed_tenants() {
    let f = Fixture::new();
    assert_eq!(f.planned(&[]), ["a", "b", "c"]);
    f.ok(&["install"]);
    assert_eq!(f.planned(&[]), Vec::<String>::new());
    assert!(f.ok(&["plan"]).contains("nothing to install"));

    write(&f.product("b").join("README"), "new\n");
    f.commit("change b");
    assert_eq!(f.planned(&[]), ["b"]);
    assert!(f.ok(&["plan"]).contains("tree changed"));
    // Plan touched nothing.
    assert_eq!(f.planned(&[]), ["b"]);
}

#[test]
fn plan_orders_by_requires_then_order() {
    let f = Fixture::new();
    f.manifest(&MANIFEST.replace(
        "order = [\"a\", \"b\", \"c\"]",
        "order = [\"c\", \"b\", \"a\"]",
    ));
    // c comes first in `order` but requires a.
    assert_eq!(f.planned(&[]), ["b", "a", "c"]);
}

#[test]
fn plan_pulls_in_a_selected_requirement_and_warns_for_an_unselected_one() {
    let f = Fixture::new();
    // c requires a >= 1.0.0, and a is not installed.
    assert_eq!(f.planned(&["c"]), ["a", "c"]);
    assert!(
        f.ok(&["plan", "c"])
            .contains("required by c (a >=1.0.0; not installed)")
    );

    f.ok(&["deselect", "a"]);
    assert_eq!(f.planned(&["c"]), ["c"]);
    let out = f.ok(&["plan", "c"]);
    assert!(
        out.contains("warning: c requires a >=1.0.0 (not installed); a is not selected here"),
        "{out}"
    );
    // A deselected tenant is out of the default plan too.
    assert_eq!(f.planned(&[]), ["b", "c"]);
    f.ok(&["select", "a"]);
    assert_eq!(f.planned(&[]), ["a", "b", "c"]);
}

// ---------------------------------------------------------------- install

#[test]
fn install_records_steps_and_versions() {
    let f = Fixture::new();
    let out = f.ok(&["install"]);
    assert!(out.contains("run 1 ok, 3 installed"), "{out}");
    for (t, v) in [("a", "1.0.0"), ("b", "2.0.0"), ("c", "1.0.0")] {
        assert!(f.ran(t));
        let rows = f.status();
        let r = rows.iter().find(|r| r["tenant"] == t).unwrap();
        assert_eq!(r["installed"], v);
        assert_eq!(r["state"], "ok");
        let log = f.ctx.klug_home.join(format!("logs/1/{t}.log"));
        let text = std::fs::read_to_string(&log).unwrap();
        assert!(text.contains(&format!("fake installer: {t} {v}")), "{text}");
        assert_eq!(
            std::fs::metadata(&log).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    // First install runs `install`; the next one, `upgrade`.
    assert_eq!(
        std::fs::read_to_string(f.home().join("ran-a")).unwrap(),
        "\n"
    );
    let reg = Registry::open_read(&f.ctx.klug_home).unwrap();
    let steps = reg.steps(1).unwrap();
    assert_eq!(steps.len(), 3);
    assert_eq!(steps[0].tenant, "a");
    assert_eq!(steps[0].from_version, None);
    assert_eq!(steps[0].to_version.as_deref(), Some("1.0.0"));
    assert_eq!(steps[0].result, "ok");
    let row = reg.tenant("a").unwrap().unwrap();
    assert_eq!(row.identity.as_deref(), Some("fake-codesign"));
    assert_eq!(row.binaries, ["~/bin/a"]);
    assert_eq!(row.sha256.len(), 1);

    write(&f.product("a").join("README"), "new\n");
    f.commit("change a");
    f.ok(&["install"]);
    assert_eq!(
        std::fs::read_to_string(f.home().join("ran-a")).unwrap(),
        "\n--upgrade\n"
    );
    let hist = f.ok(&["history"]);
    assert!(hist.contains("run 2"), "{hist}");
    assert!(hist.contains("a        1.0.0 -> 1.0.0  ok"), "{hist}");
}

#[test]
fn a_failing_installer_stops_the_run_and_the_next_run_resumes() {
    let mut f = Fixture::new();
    f.set_env("FAKE_FAIL", "b");
    let (code, out) = f.klug(&["install"]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("b failed: its installer failed"), "{out}");
    assert!(out.contains("not run: c"), "{out}");
    assert!(f.ran("a") && !f.ran("b") && !f.ran("c"));
    assert_eq!(f.state("a").0, "ok");
    assert_eq!(f.state("b").0, "failed");
    let reg = Registry::open_read(&f.ctx.klug_home).unwrap();
    assert_eq!(reg.runs().unwrap()[0].result.as_deref(), Some("failed"));
    drop(reg);

    f.clear_env("FAKE_FAIL");
    assert_eq!(f.planned(&[]), ["b", "c"]);
    let out = f.ok(&["install"]);
    assert!(out.contains("run 2 ok, 2 installed"), "{out}");
    assert_eq!(f.state("b").0, "ok");
    // a was not run again.
    assert_eq!(
        std::fs::read_to_string(f.home().join("ran-a")).unwrap(),
        "\n"
    );
}

#[test]
fn a_waiting_installer_is_reported_the_run_goes_on_and_the_next_run_retries_it() {
    let mut f = Fixture::new();
    f.set_env("FAKE_WAIT", "b");
    let (code, out) = f.klug(&["install"]);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains(
            "waiting: b: its installer changed nothing and asks to be run again later (exit 75"
        ),
        "{out}"
    );
    assert!(
        out.contains("run 1 ok, 2 installed; waiting: b (`klug install` again once it is ready)"),
        "{out}"
    );
    assert!(f.ran("a") && !f.ran("b") && f.ran("c"));
    assert_eq!(f.state("b").0, "waiting");
    let reg = Registry::open_read(&f.ctx.klug_home).unwrap();
    assert_eq!(
        reg.runs().unwrap()[0].result.as_deref(),
        Some("ok, waiting: b")
    );
    let steps = reg.steps(1).unwrap();
    assert_eq!(
        steps.iter().find(|s| s.tenant == "b").unwrap().result,
        "waiting"
    );
    drop(reg);

    // The next run tries it again, and says why.
    f.clear_env("FAKE_WAIT");
    assert_eq!(f.planned(&[]), ["b"]);
    let out = f.ok(&["install"]);
    assert!(out.contains("not installed"), "{out}");
    assert!(out.contains("run 2 ok, 1 installed"), "{out}");
    assert_eq!(f.state("b").0, "ok");

    // update: a changed product that waits is retried by the next update,
    // with the reason.
    write(&f.product("b").join("README"), "changed\n");
    f.commit("change b");
    f.set_env("FAKE_WAIT", "b");
    let out = f.ok(&["update"]);
    assert!(out.contains("waiting: b"), "{out}");
    assert!(
        out.contains("0 updated; waiting: b (`klug update` again"),
        "{out}"
    );
    f.clear_env("FAKE_WAIT");
    let out = f.ok(&["update"]);
    assert!(
        out.contains("its installer asked to wait last time (installed 2.0.0); trying again"),
        "{out}"
    );
    assert!(out.contains("1 updated"), "{out}");
    assert_eq!(f.state("b").0, "ok");
}

#[test]
fn a_tenant_not_for_this_platform_shows_as_not_here() {
    let m = MANIFEST.replace("[tenant.b]\n", "[tenant.b]\nplatforms = [\"linux\"]\n");
    let f = Fixture::with(&m, &[("a", "1.0.0"), ("b", "2.0.0"), ("c", "1.0.0")]);
    f.outside("b", "2.0.0");
    assert_eq!(f.state("b").0, "not here");
    assert_eq!(f.state("a").0, "never");
}

#[test]
fn a_runtime_dir_socket_is_in_the_surface_on_linux_only() {
    let m = MANIFEST.replace(
        "sockets = [\"~/a.sock\"]",
        "sockets = [\"~/a.sock\", \"$XDG_RUNTIME_DIR/a/sock\"]",
    );
    let mut f = Fixture::with(&m, &[("a", "1.0.0"), ("b", "2.0.0"), ("c", "1.0.0")]);
    let run = f.root.join("run");
    std::fs::create_dir_all(run.join("a")).unwrap();
    let _l = std::os::unix::net::UnixListener::bind(run.join("a/sock")).unwrap();
    let sockets = |f: &Fixture, name: &str| -> Vec<(String, bool)> {
        f.ok(&["snapshot", name]);
        let text = std::fs::read_to_string(f.ctx.klug_home.join(format!("snapshots/{name}.json")))
            .unwrap();
        let v: serde_json::Value = serde_json::from_str(&text).unwrap();
        v["entries"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["kind"] == "socket")
            .map(|e| {
                (
                    e["path"].as_str().unwrap().to_string(),
                    e["exists"].as_bool().unwrap(),
                )
            })
            .collect()
    };
    // macOS: no runtime folder, so the entry names nothing and is left out.
    assert_eq!(sockets(&f, "mac"), [("~/a.sock".to_string(), false)]);
    f.ctx.os = "linux".to_string();
    assert_eq!(
        sockets(&f, "linux"),
        [
            ("~/a.sock".to_string(), false),
            ("$XDG_RUNTIME_DIR/a/sock".to_string(), true)
        ]
    );
    // Linux with no XDG_RUNTIME_DIR in a test's isolated context: none is
    // made up (never the real /run/user/<uid>).
    f.clear_env("XDG_RUNTIME_DIR");
    assert_eq!(sockets(&f, "linux2"), [("~/a.sock".to_string(), false)]);
}

#[test]
fn a_wrong_version_after_install_is_a_failure() {
    let f = Fixture::new();
    write(&f.product("b").join("VERSION"), "1.9.0");
    f.commit("b reports the wrong version");
    let (code, out) = f.klug(&["install", "b"]);
    assert_eq!(code, 1);
    assert!(
        out.contains("installed version is 1.9.0, expected 2.0.0"),
        "{out}"
    );
    assert_eq!(f.state("b").0, "failed");
    // A failed install keeps its build for a retry.
    assert!(out.contains("kept products/b/target for a retry"), "{out}");
    assert!(f.product("b").join("target/release/b").exists());
    let plan = f.ok(&["plan"]);
    assert!(
        plan.contains("b       1.9.0 -> 2.0.0  (its last install failed (installed 1.9.0))"),
        "{plan}"
    );
    // The next successful install removes it.
    write(&f.product("b").join("VERSION"), "2.0.0");
    f.commit("b reports the right version");
    let out = f.ok(&["install", "b"]);
    assert!(out.contains("removed products/b/target"), "{out}");
    assert!(!f.product("b").join("target").exists());
}

#[test]
fn no_terminal_no_password_and_no_grant_service() {
    // Tenant a keeps a Keychain item, but nobody is at a terminal (the
    // scripted answers): no prompt, and the installers get no hook.
    let f = Fixture::new();
    write(
        &f.product("a").join("scripts/install.sh"),
        &format!(
            "{INSTALLER}echo \"hook=[${{KLUG_GRANT:-}}] sock=[${{KLUG_GRANT_SOCK:-}}]\" >> \"$HOME/env-$name\"\n"
        ),
    );
    f.commit("a records the grant variables");
    let out = f.ok(&["install", "a"]);
    assert!(!out.contains("Login keychain password"), "{out}");
    assert!(!out.contains("keychain:"), "{out}");
    assert_eq!(
        std::fs::read_to_string(f.home().join("env-a")).unwrap(),
        "hook=[] sock=[]\n"
    );
    // `klug grant` outside a run grants nothing and still exits 0.
    let out = f.ok(&["grant", "/nonexistent/build"]);
    assert!(out.contains("nothing granted"), "{out}");
}

#[test]
fn dry_run_runs_nothing() {
    let f = Fixture::new();
    let out = f.ok(&["install", "--dry-run"]);
    assert!(
        out.contains("(cd products/a && KLUG=1 scripts/install.sh)"),
        "{out}"
    );
    assert!(out.contains("then remove: products/a/target"), "{out}");
    assert!(!f.ran("a") && !f.ran("b") && !f.ran("c"));
    assert!(!f.ctx.klug_home.exists(), "dry run created KLUG_HOME");
}

#[test]
fn build_dirs_are_removed_unless_keep_build() {
    let mut f = Fixture::new();
    f.ok(&["install", "a"]);
    assert!(!f.product("a").join("target").exists());

    f.set_env("KEEP_BUILD", "1");
    f.ok(&["install", "b"]);
    assert!(f.product("b").join("target/release/b").exists());
}

// ---------------------------------------------------------------- adopt

#[test]
fn adopt_records_without_running_anything() {
    let f = Fixture::new();
    f.outside("a", "1.0.0");
    f.outside("b", "1.5.0"); // not the pin (v2.0.0)
    assert_eq!(f.state("a").0, "outside");
    let out = f.ok(&["adopt"]);
    assert!(out.contains("a: adopted 1.0.0"), "{out}");
    assert!(
        out.contains("b: installed 1.5.0 is not the pin v2.0.0; not adopted"),
        "{out}"
    );
    assert!(out.contains("c: not installed"), "{out}");
    assert!(!f.ran("a") && !f.ran("b"));
    assert_eq!(f.state("a"), ("ok".to_string(), Some(false)));
    assert_eq!(f.state("b").0, "outside");
    // Named explicitly, a refusal is a failure.
    let (code, _) = f.klug(&["adopt", "b"]);
    assert_eq!(code, 1);
    // After adopt the plan is what doesn't match: b, and c (never installed).
    assert_eq!(f.planned(&[]), ["b", "c"]);
    assert!(
        f.ok(&["plan"])
            .contains("installed outside klug: 1.5.0, pin 2.0.0")
    );
    assert!(f.ok(&["history"]).contains("adopt a"));
}

#[test]
fn an_outside_install_at_the_pin_is_not_planned() {
    let f = Fixture::new();
    f.outside("b", "2.0.0");
    assert_eq!(f.planned(&[]), ["a", "c"]);
    assert!(
        f.ok(&["plan"])
            .contains("note: b: installed outside klug at the pin")
    );
}

// ---------------------------------------------------------------- registry

#[test]
fn the_registry_is_mode_600_and_a_migration_keeps_a_copy() {
    let f = Fixture::new();
    f.ok(&["select", "a"]);
    let file = registry::path(&f.ctx.klug_home);
    assert_eq!(
        std::fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(
        std::fs::metadata(&f.ctx.klug_home)
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o700
    );
    let pre = f.ctx.klug_home.join("registry.db.pre-1");
    assert!(!pre.exists());

    let mut next: Vec<&str> = registry::MIGRATIONS.to_vec();
    next.push("ALTER TABLE tenants ADD COLUMN note TEXT");
    let reg = Registry::open_with(&f.ctx.klug_home, &next).unwrap();
    drop(reg);
    assert!(pre.exists(), "no registry.db.pre-1");
    assert_eq!(
        std::fs::metadata(&pre).unwrap().permissions().mode() & 0o777,
        0o600
    );
    // The copy is the old schema, with the old data.
    assert_eq!(user_version(&pre), 1);
    assert_eq!(user_version(&file), 2);
    // An older klug refuses a newer registry instead of guessing.
    assert!(Registry::open(&f.ctx.klug_home).is_err());
}

/// A database file's user_version, from its header (bytes 60..64).
fn user_version(path: &Path) -> u32 {
    let b = std::fs::read(path).unwrap();
    u32::from_be_bytes([b[60], b[61], b[62], b[63]])
}

// ---------------------------------------------------------------- snapshot

/// Tenant a's surface: config file and dir, agent plist, socket, app,
/// Keychain item.
fn surface(f: &Fixture) -> std::os::unix::net::UnixListener {
    let h = f.home();
    write(&h.join(".a/config.toml"), "x = 1\n");
    write(&h.join(".a/store.db"), "not read\n");
    write(
        &h.join("Library/LaunchAgents/dev.test.a.plist"),
        "<plist/>\n",
    );
    write(
        &h.join("Applications/A.app/Contents/Info.plist"),
        "<plist><dict><key>CFBundleShortVersionString</key>\n<string>1.0.0</string></dict></plist>\n",
    );
    f.keychain
        .borrow_mut()
        .insert(("dev.test.a".to_string(), "db-key".to_string()));
    std::os::unix::net::UnixListener::bind(h.join("a.sock")).unwrap()
}

fn verify(f: &Fixture) -> (i32, String) {
    f.klug(&["verify", "s1"])
}

#[test]
fn verify_passes_when_nothing_changed() {
    let f = Fixture::new();
    f.ok(&["install"]);
    let _sock = surface(&f);
    let out = f.ok(&["snapshot", "s1"]);
    assert!(
        out.contains("9 entries (3 binary, 1 app, 1 agent, 1 socket, 1 file, 1 dir, 1 keychain)"),
        "{out}"
    );
    let snap = f.ctx.klug_home.join("snapshots/s1.json");
    assert_eq!(
        std::fs::metadata(&snap).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let text = std::fs::read_to_string(&snap).unwrap();
    assert!(text.contains("\"version\": \"1.0.0\""));
    assert!(!text.contains("not read"), "a store's contents were read");
    let (code, out) = verify(&f);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("0 failures, 0 expected differences"), "{out}");
    // The default name is before-<date>, and verify takes the newest.
    assert!(f.ok(&["snapshot"]).contains("snapshot before-20"));
    assert_eq!(f.klug(&["verify"]).0, 0);
}

#[test]
fn verify_names_a_changed_config_a_missing_binary_and_a_changed_version() {
    let f = Fixture::new();
    f.ok(&["install"]);
    let _sock = surface(&f);
    f.ok(&["snapshot", "s1"]);

    write(&f.home().join(".a/config.toml"), "x = 2\n");
    let (code, out) = verify(&f);
    assert_eq!(code, 1);
    assert!(
        out.contains("FAIL      a file ~/.a/config.toml: contents changed"),
        "{out}"
    );
    write(&f.home().join(".a/config.toml"), "x = 1\n");

    std::fs::remove_file(f.home().join("bin/b")).unwrap();
    let (code, out) = verify(&f);
    assert_eq!(code, 1);
    assert!(out.contains("FAIL      b binary ~/bin/b: missing"), "{out}");
    f.outside("b", "2.0.0");

    f.outside("c", "1.0.1");
    let (code, out) = verify(&f);
    assert_eq!(code, 1);
    assert!(
        out.contains("FAIL      c binary ~/bin/c: version 1.0.0 -> 1.0.1"),
        "{out}"
    );
    f.outside("c", "1.0.0");

    std::fs::remove_file(f.home().join(".a/store.db")).unwrap();
    let (code, out) = verify(&f);
    assert_eq!(code, 1);
    assert!(
        out.contains("FAIL      a dir ~/.a: store.db is gone"),
        "{out}"
    );
    write(&f.home().join(".a/store.db"), "not read\n");

    f.keychain.borrow_mut().clear();
    let (code, out) = verify(&f);
    assert_eq!(code, 1);
    assert!(
        out.contains("FAIL      a keychain dev.test.a / db-key: missing"),
        "{out}"
    );
}

#[test]
fn a_changed_binary_hash_is_expected() {
    let f = Fixture::new();
    f.ok(&["install"]);
    let _sock = surface(&f);
    f.ok(&["snapshot", "s1"]);
    // Rebuilt: same version, different bytes.
    executable(
        &f.home().join("bin/a"),
        "#!/bin/sh\n# rebuilt\necho \"a 1.0.0\"\n",
    );
    write(&f.home().join(".a/new.log"), "x\n");
    let (code, out) = verify(&f);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("expected  a binary ~/bin/a: sha256"), "{out}");
    assert!(
        out.contains("expected  a dir ~/.a: new.log is new"),
        "{out}"
    );
    assert!(out.contains("0 failures"), "{out}");
}

// ---------------------------------------------------------------- sync

#[test]
fn sync_pulls_a_new_tag_and_refuses_a_dirty_tree() {
    let f = Fixture::with("[klug]\n", &[]);
    let home = f.home().to_path_buf();
    // The upstream repo, tagged v1.0.0.
    let up = f.root.join("upstream");
    std::fs::create_dir_all(&up).unwrap();
    write(&up.join("VERSION"), "1.0.0");
    executable(&up.join("scripts/install.sh"), INSTALLER);
    git_in(&up, &home, &["init", "-q", "-b", "main"]);
    git_in(&up, &home, &["add", "-A"]);
    git_in(&up, &home, &["commit", "-q", "-m", "1.0.0"]);
    git_in(&up, &home, &["tag", "v1.0.0"]);

    let repo = f.ctx.repo.clone();
    let up_s = up.display().to_string();
    git_in(
        &repo,
        &home,
        &[
            "subtree",
            "add",
            "-q",
            "--prefix",
            "products/s",
            &up_s,
            "v1.0.0",
        ],
    );
    f.manifest(&format!(
        "[klug]\n\n[tenant.s]\nupstream = \"{up_s}\"\ntag = \"v1.0.0\" # pinned\nversion = [\"~/bin/s\", \"--version\"]\ninstall = [\"scripts/install.sh\"]\n"
    ));
    // The mirror guard, as the real repo has it.
    let hooks = repo.join("hooks");
    std::fs::create_dir_all(&hooks).unwrap();
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/hooks/pre-commit"),
        hooks.join("pre-commit"),
    )
    .unwrap();
    git_in(&repo, &home, &["config", "core.hooksPath", "hooks"]);
    f.commit("manifest");

    write(&up.join("VERSION"), "1.1.0");
    git_in(&up, &home, &["commit", "-q", "-am", "1.1.0"]);
    git_in(&up, &home, &["tag", "v1.1.0"]);

    // Dirty: refused, nothing pulled.
    write(&repo.join("stray"), "x\n");
    let (code, out) = f.klug(&["sync", "s", "v1.1.0"]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("the working tree has changes"), "{out}");
    assert_eq!(
        std::fs::read_to_string(repo.join("products/s/VERSION")).unwrap(),
        "1.0.0"
    );
    std::fs::remove_file(repo.join("stray")).unwrap();

    // The guard refuses a hand edit under products/.
    write(&repo.join("products/s/VERSION"), "9.9.9");
    git_in(&repo, &home, &["add", "-A"]);
    let refused = Command::new("git")
        .current_dir(&repo)
        .args(["commit", "-q", "-m", "hand edit"])
        .envs(git_env(&home))
        .status()
        .unwrap();
    assert!(!refused.success(), "the mirror guard let a hand edit in");
    git_in(&repo, &home, &["reset", "-q", "--hard"]);

    let out = f.ok(&["sync", "s", "v1.1.0"]);
    assert!(out.contains("klug sync: s at v1.1.0"), "{out}");
    assert_eq!(
        std::fs::read_to_string(repo.join("products/s/VERSION")).unwrap(),
        "1.1.0"
    );
    let manifest = std::fs::read_to_string(repo.join("klug.toml")).unwrap();
    assert!(manifest.contains("tag = \"v1.1.0\"\n"), "{manifest}");
    assert_eq!(git_in(&repo, &home, &["status", "--porcelain"]), "");
    let log = git_in(&repo, &home, &["log", "--format=%s", "-3"]);
    assert!(
        log.starts_with("klug.toml: s pinned at v1.1.0\nklug sync s v1.1.0"),
        "{log}"
    );
}
