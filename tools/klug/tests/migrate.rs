//! `klug migrate`, `plan migrate`, `update`, `install` into the new layout,
//! `identity` and `backups`, against the seven products faked in a temp
//! repo. Each fake installer follows the wave 2 contract: `--migrate` moves
//! its old folders into `$KLUG_HOME/data/<t>`, installs, and on an injected
//! failure (KLUG_MIGRATE_FAIL_AFTER=rename|install) puts everything back and
//! exits non-zero. Nothing here touches the real HOME, keychain or plyd.

mod common;

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use common::*;
use klug::registry::Registry;

/// (name, version, its MOVES: "<old folder under HOME> <sub-folder of
/// data/<t>, or .>").
const PRODUCTS: [(&str, &str, &str); 7] = [
    ("issei", "3.3.0", ".config/issei ."),
    ("kludge", "8.8.0", ".kludge ."),
    ("ermine", "3.5.0", ".ermine ."),
    ("yoink", "1.2.0", ".yoink ."),
    (
        "tatami",
        "1.4.0",
        ".config/tatami config\n.local/state/tatami state",
    ),
    ("ply", "3.12.0", ".ply ."),
    ("pluck", "3.34.0", ".pluck ."),
];

const ORDER: [&str; 7] = [
    "issei", "kludge", "ermine", "yoink", "tatami", "ply", "pluck",
];

/// The contract's installer, faked. Notes what it ran (`~/order`), whether
/// `data/<t>` was there when it started (`~/saw-new-<t>`) and the signing
/// environment it got (`~/env-<t>`).
const MIGRATE_INSTALLER: &str = r#"#!/bin/sh
set -e
name=$(basename "$(pwd)")
v=$(cat VERSION)
echo "fake installer: $name $v $*"
mode=install
for a in "$@"; do
  case "$a" in --upgrade) mode=upgrade ;; --migrate) mode=migrate ;; esac
done
echo "$name $mode" >> "$HOME/order"
new="$KLUG_HOME/data/$name"
if [ -d "$new" ]; then echo "$mode" >> "$HOME/saw-new-$name"; fi
echo "SIGN_IDENTITY=${SIGN_IDENTITY:-} APP_DIR=${APP_DIR:-}" > "$HOME/env-$name"
echo "${KLUG_HOME-unset}" > "$HOME/klughome-$name"
echo "XDG_RUNTIME_DIR=${XDG_RUNTIME_DIR:-} DBUS_SESSION_BUS_ADDRESS=${DBUS_SESSION_BUS_ADDRESS:-} DISPLAY=${DISPLAY:-}" > "$HOME/session-$name"
if [ "${FAKE_FAIL:-}" = "$name" ]; then echo "failing on purpose" >&2; exit 3; fi
if [ "${FAKE_WAIT:-}" = "$name" ]; then echo "plyd holds 2 shells; waiting" >&2; exit 75; fi
moved=""
undo() {
  for e in $moved; do
    old=${e%%:*}; sub=${e#*:}
    if [ "$sub" = . ]; then src="$new"; else src="$new/$sub"; fi
    mv "$src" "$HOME/$old"
  done
  rmdir "$new" 2>/dev/null || true
}
if [ "$mode" = migrate ]; then
  while read -r old sub; do
    [ -n "$old" ] || continue
    if [ -d "$HOME/$old" ] && [ ! -L "$HOME/$old" ]; then
      if [ "$sub" = . ]; then dst="$new"; else dst="$new/$sub"; fi
      mkdir -p "$(dirname "$dst")"
      mv "$HOME/$old" "$dst"
      moved="$moved $old:$sub"
    fi
  done < MOVES
  if [ "${KLUG_MIGRATE_FAIL_AFTER:-}" = rename ]; then
    undo; echo "injected failure after rename" >&2; exit 4
  fi
fi
mkdir -p target/release "$HOME/bin"
echo built > "target/release/$name"
if [ -f "$HOME/bin/$name" ]; then cp "$HOME/bin/$name" "$HOME/bin/.$name.was"; fi
printf '#!/bin/sh\necho "%s %s"\n' "$name" "$v" > "$HOME/bin/$name"
chmod +x "$HOME/bin/$name"
if [ "$mode" = migrate ] && [ "${KLUG_MIGRATE_FAIL_AFTER:-}" = install ]; then
  if [ -f "$HOME/bin/.$name.was" ]; then mv "$HOME/bin/.$name.was" "$HOME/bin/$name"; fi
  undo; echo "injected failure after install" >&2; exit 5
fi
rm -f "$HOME/bin/.$name.was"
if [ "$mode" = migrate ] && [ "$name" = ply ] && [ -n "$moved" ]; then
  date +%s > "$new/migrated-at"
  ln -s "$new" "$HOME/.ply"
fi
echo "$*" >> "$HOME/ran-$name"
"#;

/// Old and new config entries per product, as klug.toml names them.
fn config(name: &str) -> String {
    let (old, new): (&[&str], &[&str]) = match name {
        "issei" => (&["~/.config/issei"], &["$KLUG_HOME/data/issei"]),
        "tatami" => (
            &["~/.config/tatami/config.toml", "~/.local/state/tatami"],
            &[
                "$KLUG_HOME/data/tatami/config/config.toml",
                "$KLUG_HOME/data/tatami/state",
            ],
        ),
        "pluck" => (
            &["~/.pluck/config.json", "~/.pluck"],
            &["$KLUG_HOME/data/pluck/config.json", "$KLUG_HOME/data/pluck"],
        ),
        "kludge" => (&["~/.kludge"], &["$KLUG_HOME/data/kludge"]),
        "ermine" => (&["~/.ermine"], &["$KLUG_HOME/data/ermine"]),
        "yoink" => (&["~/.yoink"], &["$KLUG_HOME/data/yoink"]),
        "ply" => (&["~/.ply"], &["$KLUG_HOME/data/ply"]),
        _ => unreachable!(),
    };
    let all: Vec<String> = old.iter().chain(new).map(|s| format!("{s:?}")).collect();
    format!("[{}]", all.join(", "))
}

fn manifest() -> String {
    let mut m = String::from(
        r#"[klug]
order = ["ply", "kludge", "issei", "tatami", "ermine", "yoink", "pluck"]
config = ["~/.config/dhishumb/recovery.pub", "$KLUG_HOME/recovery.pub"]
# Never the real /Applications, even though it is writable here.
app_dirs = ["~/Applications"]
old_identities = ["hoarder-codesign"]
"#,
    );
    for (n, v, _) in PRODUCTS {
        let app = if n == "pluck" {
            "apps = [\"$APP_DIR/Pluck.app\"]\n"
        } else {
            ""
        };
        m.push_str(&format!(
            r#"
[tenant.{n}]
upstream = "none"
tag = "v{v}"
binaries = ["~/bin/{n}"]
version = ["~/bin/{n}", "--version"]
install = ["scripts/install.sh"]
upgrade = ["scripts/install.sh", "--upgrade"]
build = ["sh", "-c", "mkdir -p target && echo built > target/built && [ \"${{FAKE_BUILD_FAIL:-}}\" != {n} ]"]
old_identity = "{n}-codesign"
backup_exclude = {excl}
keychain = [["dev.test.{n}", "db-key"]]
config = {cfg}
{app}"#,
            cfg = config(n),
            excl = if n == "kludge" { "[\"models\"]" } else { "[]" },
        ));
    }
    m
}

fn fixture() -> Fixture {
    let tenants: Vec<(&str, &str)> = PRODUCTS.iter().map(|(n, v, _)| (*n, *v)).collect();
    let mut f = Fixture::with_installer(&manifest(), &tenants, MIGRATE_INSTALLER);
    for (n, _, moves) in PRODUCTS {
        write(&f.product(n).join("MOVES"), &format!("{moves}\n"));
    }
    f.commit("moves");
    f.set_env("KLUG_SCRATCH", "1");
    f
}

/// The home Mac as it is today: each product installed at its pin by its
/// own installer, with its old folder, and the shared recovery recipient.
fn seed(f: &Fixture) {
    let h = f.home();
    write(&h.join(".config/issei/issei.db"), "issei store\n");
    write(&h.join(".kludge/kludge.db"), "kludge store\n");
    write(
        &h.join(".kludge/models/bge-small-en-v1.5/model.onnx"),
        "a big model\n",
    );
    write(&h.join(".ermine/config.toml"), "ermine = 1\n");
    write(&h.join(".yoink/vault.yoink"), "vault\n");
    write(&h.join(".config/tatami/config.toml"), "tatami = 1\n");
    write(&h.join(".local/state/tatami/state.json"), "{}\n");
    write(&h.join(".ply/config.toml"), "ply = 1\n");
    write(&h.join(".ply/shell/rc"), "# rc\n");
    write(&h.join(".pluck/config.json"), "{}\n");
    write(&h.join(".config/dhishumb/recovery.pub"), "age1recipient\n");
    for (n, v, _) in PRODUCTS {
        f.outside(n, v);
        f.keychain
            .borrow_mut()
            .insert((format!("dev.test.{n}"), "db-key".to_string()));
    }
}

fn root(f: &Fixture) -> &Path {
    &f.ctx.klug_home
}

fn data(f: &Fixture, t: &str) -> PathBuf {
    root(f).join("data").join(t)
}

/// The products a `--migrate` ran for, in order.
fn migrated_order(f: &Fixture) -> Vec<String> {
    std::fs::read_to_string(f.home().join("order"))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.strip_suffix(" migrate").map(str::to_string))
        .collect()
}

fn mode(p: &Path) -> u32 {
    std::fs::metadata(p).unwrap().permissions().mode() & 0o777
}

fn tar_list(tar: &Path) -> Vec<String> {
    let out = Command::new("tar").arg("-tf").arg(tar).output().unwrap();
    assert!(out.status.success());
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(|l| l.trim_end_matches('/').to_string())
        .collect()
}

fn backup_dirs(f: &Fixture) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(root(f).join("backups"))
        .map(|rd| rd.flatten().map(|e| e.path()).collect())
        .unwrap_or_default();
    v.sort();
    v
}

fn is_link(p: &Path) -> bool {
    p.symlink_metadata()
        .is_ok_and(|m| m.file_type().is_symlink())
}

// ---------------------------------------------------------------- migrate

#[test]
fn migrate_moves_each_product_in_order_backs_up_verifies_and_cleans_up() {
    let f = fixture();
    seed(&f);
    let h = f.home().to_path_buf();
    // Leftovers an installer can leave.
    write(&h.join("bin/issei.prev"), "old issei\n");
    write(&h.join("bin/.ply.prev"), "old ply\n");
    write(
        &h.join("Applications/.Pluck.app.prev/Contents/Info.plist"),
        "<plist/>\n",
    );
    // Tatami's old socket folder, with a socket nobody listens on.
    std::fs::create_dir_all(h.join(".tatami/run")).unwrap();
    drop(std::os::unix::net::UnixListener::bind(h.join(".tatami/run/sock")).unwrap());
    // Pluck's source moved on: the migrate installs a newer build than the pin.
    write(&f.product("pluck").join("VERSION"), "3.34.1");
    f.commit("pluck 3.34.1");

    let out = f.ok(&["migrate", "--allow-untagged"]);
    assert_eq!(migrated_order(&f), ORDER, "{out}");

    // Each folder is in data/<t>, Tatami's two as config/ and state/, and
    // Kludge's model moved with it.
    assert!(data(&f, "issei").join("issei.db").is_file());
    assert!(
        data(&f, "kludge")
            .join("models/bge-small-en-v1.5/model.onnx")
            .is_file()
    );
    assert!(data(&f, "tatami").join("config/config.toml").is_file());
    assert!(data(&f, "tatami").join("state/state.json").is_file());
    assert!(data(&f, "pluck").join("config.json").is_file());
    for old in [".config/issei", ".kludge", ".ermine", ".yoink", ".pluck"] {
        assert!(!h.join(old).exists(), "{old} is still there\n{out}");
    }
    assert!(!h.join(".config/tatami").exists() && !h.join(".local/state/tatami").exists());
    // Ply's bridge stays while plyd's answer is unknown; it was asked about
    // shells started before Ply's own move time, with klug.toml's ply.
    assert!(is_link(&h.join(".ply")));
    assert!(out.contains("couldn't ask plyd"), "{out}");
    let moved: i64 = std::fs::read_to_string(data(&f, "ply").join("migrated-at"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert_eq!(*f.fake.ply_asked.borrow(), [(h.join("bin/ply"), moved + 1)]);

    // One backup folder, mode 700, a tar per product, mode 600.
    let dirs = backup_dirs(&f);
    assert_eq!(dirs.len(), 1, "{dirs:?}");
    let b = &dirs[0];
    assert!(
        b.file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("migrate-20"),
        "{b:?}"
    );
    assert_eq!(mode(&root(&f).join("backups")), 0o700);
    assert_eq!(mode(b), 0o700);
    for n in ORDER {
        let tar = b.join(format!("{n}.tar"));
        assert_eq!(mode(&tar), 0o600, "{n}");
    }
    let kludge = tar_list(&b.join("kludge.tar"));
    assert!(
        kludge.contains(&".kludge/kludge.db".to_string()),
        "{kludge:?}"
    );
    assert!(
        !kludge.iter().any(|p| p.contains("models")),
        "the model was backed up: {kludge:?}"
    );
    let tatami = tar_list(&b.join("tatami.tar"));
    assert!(
        tatami.contains(&".config/tatami/config.toml".to_string()),
        "{tatami:?}"
    );
    assert!(
        tatami.contains(&".local/state/tatami/state.json".to_string()),
        "{tatami:?}"
    );
    assert!(tar_list(&b.join("ply.tar")).contains(&".ply/shell/rc".to_string()));
    // No stray file list left behind.
    let names: Vec<String> = std::fs::read_dir(b)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names.len(), 7, "{names:?}");

    // recovery.pub: copied (mode 600), and the old one removed at the end.
    let rec = root(&f).join("recovery.pub");
    assert_eq!(std::fs::read_to_string(&rec).unwrap(), "age1recipient\n");
    assert_eq!(mode(&rec), 0o600);
    assert!(!h.join(".config/dhishumb").exists(), "{out}");

    // Verify passed with the moves and klug's own new version expected;
    // leftovers and the dead socket's folder went.
    assert!(out.contains(" 0 failures"), "{out}");
    assert!(out.contains("moved to"), "{out}");
    assert!(
        out.contains("pluck binary ~/bin/pluck: version 3.34.0 -> 3.34.1 (installed by klug)"),
        "{out}"
    );
    assert!(out.contains("ok: pluck 3.34.1 in"), "{out}");
    assert!(out.contains("klug.toml pins v3.34.0"), "{out}");
    assert!(!h.join(".tatami").exists(), "{out}");
    assert!(!h.join("bin/issei.prev").exists());
    assert!(!h.join("bin/.ply.prev").exists());
    assert!(!h.join("Applications/.Pluck.app.prev").exists());

    // The installers got the one identity and the app folder; scratch makes
    // no certificate.
    assert_eq!(
        std::fs::read_to_string(h.join("env-issei")).unwrap().trim(),
        format!(
            "SIGN_IDENTITY=klugutils-codesign APP_DIR={}",
            h.join("Applications").display()
        )
    );
    assert!(f.fake.created.borrow().is_empty());
    // Builds were run first and removed after.
    for n in ORDER {
        assert!(!f.product(n).join("target").exists(), "{n}");
    }

    // Recorded: the run, a step per product with its backup and log.
    let reg = Registry::open_read(root(&f)).unwrap();
    let runs = reg.runs().unwrap();
    assert_eq!(runs[0].command, "migrate");
    assert_eq!(runs[0].result.as_deref(), Some("ok"));
    let steps = reg.steps(runs[0].id).unwrap();
    assert_eq!(steps.len(), 7);
    assert!(
        steps
            .iter()
            .all(|s| s.result == "ok" && s.backup_path.is_some())
    );
    assert!(
        root(&f)
            .join(format!("logs/{}/klug.log", runs[0].id))
            .is_file()
    );
    assert!(
        root(&f)
            .join(format!("logs/{}/kludge.log", runs[0].id))
            .is_file()
    );
    assert!(
        root(&f)
            .join(format!("logs/{}/kludge.build.log", runs[0].id))
            .is_file()
    );
    drop(reg);

    // Again: nothing left to move, nothing run.
    let again = f.ok(&["migrate", "--allow-untagged"]);
    assert_eq!(migrated_order(&f).len(), 7, "{again}");
    assert!(
        again.contains("every selected product is in the new layout already"),
        "{again}"
    );
}

#[test]
fn an_injected_failure_stops_the_run_and_a_second_run_carries_on() {
    let mut f = fixture();
    seed(&f);
    let h = f.home().to_path_buf();
    f.set_env("KLUG_MIGRATE_FAIL_AFTER", "rename");
    f.set_env("KLUG_MIGRATE_FAIL_AT", "yoink");
    let (code, out) = f.klug(&["migrate", "--allow-untagged"]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("klug migrate: yoink failed"), "{out}");
    assert!(out.contains("its data is in ~/.yoink (as before)"), "{out}");
    assert!(
        out.contains("migrated and working: issei kludge ermine"),
        "{out}"
    );
    assert!(out.contains("not run: tatami ply pluck"), "{out}");
    assert!(
        out.contains("`klug migrate` again carries on from yoink"),
        "{out}"
    );
    assert_eq!(migrated_order(&f), ["issei", "kludge", "ermine", "yoink"]);
    // The first three moved; the fourth is back; the rest untouched.
    assert!(data(&f, "ermine").is_dir() && !h.join(".ermine").exists());
    assert!(h.join(".yoink/vault.yoink").is_file() && !data(&f, "yoink").exists());
    assert!(h.join(".pluck").is_dir());
    // recovery.pub was copied, not moved: the unmigrated products still
    // read the old one.
    assert!(h.join(".config/dhishumb/recovery.pub").is_file());
    assert!(root(&f).join("recovery.pub").is_file());
    // Build folders of the products not reached are gone too.
    assert!(!f.product("pluck").join("target").exists());
    let reg = Registry::open_read(root(&f)).unwrap();
    assert_eq!(reg.runs().unwrap()[0].result.as_deref(), Some("failed"));
    assert_eq!(reg.tenant("yoink").unwrap().unwrap().state, "failed");
    drop(reg);

    f.clear_env("KLUG_MIGRATE_FAIL_AFTER");
    f.clear_env("KLUG_MIGRATE_FAIL_AT");
    let out = f.ok(&["migrate", "--allow-untagged"]);
    // The moved three are skipped; it carries on from yoink.
    assert_eq!(
        migrated_order(&f),
        [
            "issei", "kludge", "ermine", "yoink", "yoink", "tatami", "ply", "pluck"
        ],
        "{out}"
    );
    assert!(out.contains("current: skipped"), "{out}");
    assert!(data(&f, "yoink").join("vault.yoink").is_file());
    assert!(!h.join(".config/dhishumb/recovery.pub").exists(), "{out}");
    // The second run backed up only what it moved, in a folder of its own.
    let dirs = backup_dirs(&f);
    assert_eq!(dirs.len(), 2, "{dirs:?}");
    assert!(dirs[1].to_string_lossy().ends_with("-2"), "{dirs:?}");
    assert!(dirs[1].join("yoink.tar").is_file() && !dirs[1].join("issei.tar").exists());
    // It verified against the first run's snapshot.
    let reg = Registry::open_read(root(&f)).unwrap();
    assert_eq!(reg.runs().unwrap()[0].result.as_deref(), Some("ok"));
}

#[test]
fn a_failure_after_install_puts_the_old_binary_back() {
    let mut f = fixture();
    seed(&f);
    f.set_env("KLUG_MIGRATE_FAIL_AFTER", "install");
    let (code, out) = f.klug(&["migrate", "--allow-untagged"]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("klug migrate: issei failed"), "{out}");
    // The contract's rollback, as the fake installer does it.
    let bin = std::fs::read_to_string(f.home().join("bin/issei")).unwrap();
    assert!(bin.contains("outside klug"), "{bin}");
    assert!(f.home().join(".config/issei/issei.db").is_file());
    assert_eq!(migrated_order(&f), ["issei"]);
}

#[test]
fn cleanup_waits_while_any_installed_product_is_unmigrated() {
    let f = fixture();
    seed(&f);
    let h = f.home().to_path_buf();
    let out = f.ok(&["migrate", "issei", "--allow-untagged"]);
    assert_eq!(migrated_order(&f), ["issei"]);
    assert!(
        out.contains("cleanup waits: kludge ermine yoink tatami ply pluck still in the old layout"),
        "{out}"
    );
    assert!(data(&f, "issei").join("issei.db").is_file());
    // Nothing a product not yet moved reads was removed.
    assert!(h.join(".config/dhishumb/recovery.pub").is_file());
    assert!(h.join(".kludge").is_dir());
    // Named products narrow detection to them.
    assert!(!out.contains("kludge  8.8.0"), "{out}");
}

/// megabox, 2026-11-27: Ply moved while Kludge, not installed and
/// deselected, still had its data in ~/.kludge. Cleanup ran (every
/// installed product had moved) and told the user to remove ~/.kludge by
/// hand. A product's old folder that holds its data and has no data/<t>
/// is left alone: nothing pruned in it, no advice to delete it.
#[test]
fn cleanup_leaves_alone_the_data_of_a_product_not_moved() {
    let f = fixture();
    let h = f.home().to_path_buf();
    write(&h.join(".ply/config.toml"), "ply = 1\n");
    f.outside("ply", "3.12.0");
    write(&h.join(".kludge/kludge.db"), "kludge store\n");
    std::fs::create_dir_all(h.join(".kludge/models/empty")).unwrap();
    std::fs::create_dir_all(h.join(".kludge/run")).unwrap();
    drop(std::os::unix::net::UnixListener::bind(h.join(".kludge/run/server.sock")).unwrap());
    for t in ["kludge", "issei", "ermine", "yoink", "tatami", "pluck"] {
        f.ok(&["deselect", t]);
    }

    let out = f.ok(&["migrate", "--allow-untagged"]);
    assert_eq!(migrated_order(&f), ["ply"], "{out}");
    assert!(out.contains("klug migrate: done"), "{out}");
    assert!(
        out.contains("  left alone ~/.kludge: kludge's data, not moved (`klug migrate kludge` installs kludge and moves it)"),
        "{out}"
    );
    assert!(!out.contains("kept ~/.kludge"), "{out}");
    assert!(!out.contains("remove it yourself"), "{out}");
    // Nothing in it was pruned: the empty folder and the stale socket stay.
    assert!(h.join(".kludge/kludge.db").is_file());
    assert!(h.join(".kludge/models/empty").is_dir());
    assert!(h.join(".kludge/run/server.sock").symlink_metadata().is_ok());
    // And migrate moves it later, when asked.
    f.ok(&["migrate", "kludge", "--allow-untagged"]);
    assert!(data(&f, "kludge").join("kludge.db").is_file());
    assert!(!h.join(".kludge").exists());
}

#[test]
fn preflight_refuses_and_changes_nothing() {
    let mut f = fixture();
    seed(&f);
    let h = f.home().to_path_buf();
    let nothing_changed = |f: &Fixture| {
        assert!(!root(f).join("data").exists());
        assert!(!root(f).join("backups").exists());
        assert!(!root(f).join("recovery.pub").exists());
        assert!(h.join(".kludge/kludge.db").is_file());
        assert!(migrated_order(f).is_empty());
        for n in ORDER {
            assert!(!f.product(n).join("target").exists(), "{n} build left");
        }
    };

    // A feature branch is not what installs.
    git_in(&f.ctx.repo, &h, &["checkout", "-q", "-b", "feature"]);
    let (code, out) = f.klug(&["migrate"]);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains("HEAD is on branch feature, not main: main is what installs (`git checkout main`); --allow-unreleased migrates it anyway; nothing was changed"),
        "{out}"
    );
    nothing_changed(&f);

    // Exactly at a klug-* tag is a release, whatever the branch.
    git_in(&f.ctx.repo, &h, &["tag", "klug-2026.11.20"]);
    f.set_env("FAKE_BUILD_FAIL", "kludge");
    let (code, out) = f.klug(&["migrate"]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("release: at klug-2026.11.20"), "{out}");
    assert!(out.contains("kludge does not build"), "{out}");
    nothing_changed(&f);
    f.clear_env("FAKE_BUILD_FAIL");

    // Uncommitted changes under products/ are not the tag.
    write(&f.product("issei").join("VERSION"), "3.3.1");
    let (code, out) = f.klug(&["migrate"]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("with uncommitted changes"), "{out}");
    write(&f.product("issei").join("VERSION"), "3.3.0");

    // Both folders: klug won't guess.
    std::fs::create_dir_all(data(&f, "kludge")).unwrap();
    let (code, out) = f.klug(&["migrate"]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("kludge: both folders exist"), "{out}");
    std::fs::remove_dir_all(root(&f).join("data")).unwrap();

    // A different recovery.pub in the root is never overwritten.
    write(&root(&f).join("recovery.pub"), "someone else\n");
    let (code, out) = f.klug(&["migrate"]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("klug never overwrites it"), "{out}");
    std::fs::remove_file(root(&f).join("recovery.pub")).unwrap();
    nothing_changed(&f);

    let reg = Registry::open_read(root(&f)).unwrap();
    assert!(
        reg.runs()
            .unwrap()
            .iter()
            .all(|r| r.result.as_deref() == Some("preflight failed"))
    );
    drop(reg);
    // Tagged and clean, it goes.
    f.ok(&["migrate"]);
    assert_eq!(migrated_order(&f), ORDER);
}

#[test]
fn without_scratch_the_identity_is_made_first_and_signs_every_installer() {
    let mut f = fixture();
    seed(&f);
    f.clear_env("KLUG_SCRATCH");
    f.ok(&["migrate", "--allow-untagged"]);
    assert_eq!(*f.fake.created.borrow(), ["klugutils-codesign"]);
    for n in ORDER {
        let env = std::fs::read_to_string(f.home().join(format!("env-{n}"))).unwrap();
        assert!(
            env.starts_with("SIGN_IDENTITY=klugutils-codesign "),
            "{n}: {env}"
        );
    }
    // Made once: a second run finds it.
    f.ok(&["migrate", "--allow-untagged"]);
    assert_eq!(f.fake.created.borrow().len(), 1);
}

#[test]
fn a_product_with_no_folder_yet_starts_in_the_new_layout() {
    let f = fixture();
    seed(&f);
    std::fs::remove_dir_all(f.home().join(".yoink")).unwrap();
    let out = f.ok(&["migrate", "--allow-untagged"]);
    assert!(out.contains("no folder yet"), "{out}");
    assert_eq!(
        std::fs::read_to_string(f.home().join("saw-new-yoink")).unwrap(),
        "migrate\n"
    );
    assert!(!backup_dirs(&f)[0].join("yoink.tar").exists());
}

#[test]
fn the_ply_symlink_goes_only_when_plyd_says_no_old_shell_is_left() {
    let f = fixture();
    seed(&f);
    let link = f.home().join(".ply");
    f.fake.ply_shells.set(Some(true));
    let out = f.ok(&["migrate", "--allow-untagged"]);
    assert!(
        out.contains("shells from before the migrate still run"),
        "{out}"
    );
    assert!(is_link(&link));

    // `klug update` asks again; still unknown keeps it.
    f.fake.ply_shells.set(None);
    let out = f.ok(&["update"]);
    assert!(out.contains("couldn't ask plyd"), "{out}");
    assert!(is_link(&link));

    f.fake.ply_shells.set(Some(false));
    let out = f.ok(&["update"]);
    assert!(out.contains("removed the ~/.ply symlink"), "{out}");
    assert!(!link.exists() && !is_link(&link));
    assert!(data(&f, "ply").join("config.toml").is_file());
    // Done: update says nothing more about it.
    let out = f.ok(&["update"]);
    assert!(!out.contains("symlink"), "{out}");
}

// ---------------------------------------------------------------- plan migrate

/// Every path under `dir` with its size and mtime.
fn tree(dir: &Path) -> Vec<(PathBuf, u64, std::time::SystemTime)> {
    let mut v = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(p) = stack.pop() {
        let Ok(md) = p.symlink_metadata() else {
            continue;
        };
        v.push((p.clone(), md.len(), md.modified().unwrap()));
        if md.is_dir() {
            for e in std::fs::read_dir(&p).unwrap().flatten() {
                stack.push(e.path());
            }
        }
    }
    v.sort();
    v
}

#[test]
fn a_waiting_product_is_reported_the_others_move_and_the_next_run_moves_it() {
    let mut f = fixture();
    seed(&f);
    let h = f.home().to_path_buf();
    f.set_env("FAKE_WAIT", "ply");
    let (code, out) = f.klug(&["migrate", "--allow-untagged"]);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains(
            "waiting: ply: its installer changed nothing and asks to be run again later (exit 75"
        ),
        "{out}"
    );
    // Its installer ran (and waited); the one after it still ran.
    assert_eq!(migrated_order(&f), ORDER, "{out}");
    assert!(data(&f, "pluck").join("config.json").is_file());
    assert!(h.join(".ply").is_dir() && !is_link(&h.join(".ply")));
    assert!(!data(&f, "ply").exists());
    assert!(
        out.contains("cleanup waits: ply still in the old layout"),
        "{out}"
    );
    assert!(
        out.contains("klug migrate: moved issei kludge ermine yoink tatami pluck; waiting: ply"),
        "{out}"
    );
    // Nothing a product not yet moved reads was removed.
    assert!(h.join(".config/dhishumb/recovery.pub").is_file());
    let reg = Registry::open_read(root(&f)).unwrap();
    let run = reg.runs().unwrap()[0].clone();
    assert_eq!(run.result.as_deref(), Some("ok, waiting: ply"));
    let steps = reg.steps(run.id).unwrap();
    assert_eq!(
        steps.iter().find(|s| s.tenant == "ply").unwrap().result,
        "waiting"
    );
    drop(reg);
    assert_eq!(f.state("ply").0, "waiting");

    // Ready: the next run moves it, skips the moved ones, and cleans up.
    f.clear_env("FAKE_WAIT");
    let out = f.ok(&["migrate", "--allow-untagged"]);
    assert!(data(&f, "ply").join("config.toml").is_file(), "{out}");
    assert!(is_link(&h.join(".ply")));
    let mut again = ORDER.to_vec();
    again.push("ply");
    assert_eq!(migrated_order(&f), again, "{out}");
    assert!(out.contains("cleanup:"), "{out}");
    assert!(!h.join(".config/dhishumb/recovery.pub").exists(), "{out}");
    assert_eq!(f.state("ply").0, "ok");
}

#[test]
fn on_linux_installers_get_the_session_and_no_signing() {
    let mut f = fixture();
    seed(&f);
    f.ctx.os = "linux".to_string();
    let run = f.root.join("run").display().to_string();
    f.set_env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent/bus");
    f.set_env("DISPLAY", ":77");
    let out = f.ok(&["plan", "migrate"]);
    for want in [
        format!(
            "session: each installer gets XDG_RUNTIME_DIR={run} DBUS_SESSION_BUS_ADDRESS=unix:path=/nonexistent/bus DISPLAY=:77"
        ),
        "secret service: could not ask the session bus".to_string(),
        "identity: skipped (KLUG_SCRATCH=1".to_string(),
        "one whose installer asks to wait (exit 75) is reported and the rest go on".to_string(),
        "(cd products/ply && KLUG=1 scripts/install.sh --migrate)".to_string(),
    ] {
        assert!(out.contains(&want), "missing {want:?} in:\n{out}");
    }
    assert!(
        !out.contains("SIGN_IDENTITY") && !out.contains("APP_DIR"),
        "{out}"
    );
    assert!(!out.contains("display: none"), "{out}");
    assert!(!out.contains("not installed here"), "{out}");

    let out = f.ok(&["migrate", "--allow-untagged"]);
    for n in ORDER {
        assert_eq!(
            std::fs::read_to_string(f.home().join(format!("env-{n}")))
                .unwrap()
                .trim(),
            "SIGN_IDENTITY= APP_DIR=",
            "{n}: {out}"
        );
        assert_eq!(
            std::fs::read_to_string(f.home().join(format!("session-{n}")))
                .unwrap()
                .trim(),
            format!(
                "XDG_RUNTIME_DIR={run} DBUS_SESSION_BUS_ADDRESS=unix:path=/nonexistent/bus DISPLAY=:77"
            ),
            "{n}"
        );
    }
    // No .app folder is recorded on Linux.
    let reg = Registry::open_read(root(&f)).unwrap();
    assert_eq!(reg.machine("app_dir").unwrap(), None);
    drop(reg);

    // No DISPLAY: the plan says what that means for a locked keyring.
    f.clear_env("DISPLAY");
    let out = f.ok(&["plan", "migrate"]);
    assert!(out.contains("display: none (DISPLAY is unset"), "{out}");
}

#[test]
fn adopt_points_an_old_layout_product_below_its_pin_at_migrate() {
    let f = fixture();
    seed(&f);
    f.outside("ply", "2.1.0");
    let (code, out) = f.klug(&["adopt", "ply"]);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains(&format!(
            "ply: installed 2.1.0 is not the pin v3.12.0; not adopted (`klug migrate` upgrades it and moves ~/.ply into {})",
            klug::util::tilde(&data(&f, "ply"), f.home())
        )),
        "{out}"
    );
    // At the pin it is adopted; with no old folder the hint is install.
    // plan migrate names what isn't installed and how to install it.
    std::fs::remove_file(f.home().join("bin/pluck")).unwrap();
    std::fs::remove_dir_all(f.home().join(".pluck")).unwrap();
    let out = f.ok(&["plan", "migrate"]);
    assert!(
        out.contains("then: pluck not installed here; `klug install pluck` installs it"),
        "{out}"
    );
    let out = f.ok(&["adopt", "kludge"]);
    assert!(out.contains("kludge: adopted 8.8.0"), "{out}");
    std::fs::remove_dir_all(f.home().join(".config/issei")).unwrap();
    f.outside("issei", "3.0.0");
    let (_, out) = f.klug(&["adopt", "issei"]);
    assert!(
        out.contains("not adopted (`klug install issei` installs the pin)"),
        "{out}"
    );
}

#[test]
fn plan_migrate_prints_every_step_and_changes_nothing() {
    let f = fixture();
    seed(&f);
    git_in(&f.ctx.repo, f.home(), &["checkout", "-q", "-b", "feature"]);
    let before = tree(&f.root);
    let out = f.ok(&["plan", "migrate"]);
    assert_eq!(
        tree(&f.root),
        before,
        "plan migrate changed something:\n{out}"
    );
    assert!(!root(&f).exists());
    for want in [
        "1. detect",
        "kludge  8.8.0          moves ~/.kludge -> ",
        "release: FAILS: HEAD is on branch feature, not main",
        "build: (cd products/issei && sh -c",
        "the backup needs about",
        "identity: skipped (KLUG_SCRATCH=1",
        "snapshot: would take migrate-20",
        "3. recovery.pub: copy ~/.config/dhishumb/recovery.pub -> ",
        "kludge.tar: ~/.kludge (",
        "left out: models/",
        "tatami.tar: ~/.config/tatami + ~/.local/state/tatami",
        "1. issei",
        "7. pluck",
        "SIGN_IDENTITY=klugutils-codesign APP_DIR=",
        "KLUG=1 scripts/install.sh --migrate",
        "6. verify against migrate-20",
        "remove ~/.kludge once it is empty",
        "remove ~/.config/dhishumb/recovery.pub",
        "the ~/.ply -> ",
        "migrate would refuse: not a release (main, or a klug-* tag)",
    ] {
        assert!(out.contains(want), "missing {want:?} in:\n{out}");
    }
    let out = f.ok(&["plan", "migrate", "kludge", "--allow-untagged"]);
    assert!(
        out.contains("it would wait: issei ermine yoink tatami ply pluck"),
        "{out}"
    );
    assert!(out.contains("klug plan migrate: ready"), "{out}");
}

// ---------------------------------------------------------------- install

#[test]
fn install_makes_the_new_folder_before_a_first_install() {
    let f = fixture();
    // Nothing installed: it asks, and only the chosen ones install.
    f.answer(&["ply pluck"]);
    let out = f.ok(&["install"]);
    assert!(out.contains("Install which?"), "{out}");
    assert!(out.contains("selected: ply pluck"), "{out}");
    assert!(f.ran("ply") && f.ran("pluck") && !f.ran("issei"));
    for n in ["ply", "pluck"] {
        assert_eq!(
            std::fs::read_to_string(f.home().join(format!("saw-new-{n}"))).unwrap(),
            "install\n"
        );
        assert_eq!(mode(&data(&f, n)), 0o700);
    }
    let rows = f.status();
    let sel = |t: &str| rows.iter().find(|r| r["tenant"] == t).unwrap()["selected"].clone();
    assert_eq!(sel("issei"), false);
    assert_eq!(sel("pluck"), true);
    // A fresh machine starts on the one certificate (not under scratch).
    assert!(f.fake.created.borrow().is_empty());

    // Adding one later; an old folder is never shadowed by a new one.
    write(&f.home().join(".kludge/kludge.db"), "old\n");
    f.ok(&["install", "kludge", "issei"]);
    assert!(!data(&f, "kludge").exists());
    assert!(!f.home().join("saw-new-kludge").exists());
    assert!(data(&f, "issei").is_dir());
}

#[test]
fn a_new_machine_install_creates_the_identity_and_an_unknown_name_is_asked_again() {
    let mut f = fixture();
    f.clear_env("KLUG_SCRATCH");
    f.answer(&["ply nosuch", "ply"]);
    let out = f.ok(&["install"]);
    assert!(out.contains("not a product for macos: nosuch"), "{out}");
    assert_eq!(*f.fake.created.borrow(), ["klugutils-codesign"]);
    let env = std::fs::read_to_string(f.home().join("env-ply")).unwrap();
    assert!(
        env.starts_with("SIGN_IDENTITY=klugutils-codesign "),
        "{env}"
    );
}

#[test]
fn installers_get_klug_home_only_when_klug_was_given_one() {
    // klug_paths::is_real_dir is false whenever KLUG_HOME is set, so a real
    // run that set it would make every product look for a hashed Keychain
    // account instead of db-key.
    let mut f = fixture();
    f.ok(&["install", "issei"]);
    assert_eq!(
        std::fs::read_to_string(f.home().join("klughome-issei"))
            .unwrap()
            .trim(),
        root(&f).display().to_string()
    );
    if std::env::var_os("KLUG_HOME").is_none() {
        f.clear_env("KLUG_HOME");
        f.ok(&["install", "yoink"]);
        assert_eq!(
            std::fs::read_to_string(f.home().join("klughome-yoink"))
                .unwrap()
                .trim(),
            "unset"
        );
    }
}

// ---------------------------------------------------------------- update

#[test]
fn update_upgrades_only_the_changed_products_and_says_when_behind() {
    let f = Fixture::new();
    f.ok(&["install"]);
    let h = f.home().to_path_buf();
    let runs = |t: &str| std::fs::read_to_string(h.join(format!("ran-{t}"))).unwrap();

    // Nothing changed: nothing runs.
    let out = f.ok(&["update"]);
    assert!(out.contains("nothing to install"), "{out}");

    write(&f.product("b").join("README"), "fix\n");
    f.commit("fix b");
    // origin is one commit ahead (a remote-tracking ref only; no fetch).
    let repo = f.ctx.repo.clone();
    write(&repo.join("NEWS"), "later\n");
    f.commit("later");
    git_in(
        &repo,
        &h,
        &["update-ref", "refs/remotes/origin/main", "HEAD"],
    );
    git_in(&repo, &h, &["reset", "-q", "--hard", "HEAD~1"]);
    git_in(
        &repo,
        &h,
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/main",
        ],
    );

    let out = f.ok(&["update"]);
    assert!(
        out.contains("this checkout is 1 commit behind origin/main (as of the last fetch)"),
        "{out}"
    );
    assert!(out.contains("klug: run 2 ok, 1 updated"), "{out}");
    assert_eq!(runs("b"), "\n--upgrade\n");
    assert_eq!(runs("a"), "\n");
    assert_eq!(runs("c"), "\n");
    assert!(!f.product("b").join("target").exists());
    // It pulled nothing.
    assert!(!repo.join("NEWS").exists());

    // A product that isn't installed is install's, not update's.
    let g = Fixture::new();
    g.ok(&["install", "a"]);
    let out = g.ok(&["update"]);
    assert!(out.contains("nothing to install"), "{out}");
    assert!(!g.ran("b"));
}

// ---------------------------------------------------------------- backups

#[test]
fn backups_delete_lists_each_with_size_and_date_and_asks() {
    let f = fixture();
    let b = root(&f).join("backups");
    for (n, bytes) in [
        ("migrate-2026-11-01", 10),
        ("migrate-2026-11-02", 2000),
        ("migrate-2026-11-03", 5),
        ("migrate-2026-11-03-2", 5),
    ] {
        write(&b.join(n).join("x.tar"), &"x".repeat(bytes));
    }
    let out = f.ok(&["backups"]);
    assert!(
        out.contains("migrate-2026-11-02  2.0 KB  2026-11-02  (x.tar)"),
        "{out}"
    );
    assert!(out.contains("4 backups"), "{out}");

    // Enter keeps everything.
    let out = f.ok(&["backups", "delete"]);
    assert!(
        out.contains("Delete migrate-2026-11-01 (10 B, 2026-11-01)? [y/N/a"),
        "{out}"
    );
    assert!(out.contains("0 of 4 deleted"), "{out}");
    assert_eq!(backup_dirs(&f).len(), 4);

    // n keeps one, y deletes one, a deletes it and the rest.
    f.answer(&["n", "y", "a"]);
    let out = f.ok(&["backups", "delete"]);
    assert!(out.contains("kept migrate-2026-11-01"), "{out}");
    assert!(out.contains("3 of 4 deleted"), "{out}");
    assert_eq!(backup_dirs(&f), [b.join("migrate-2026-11-01")]);

    // By name, still asked.
    f.answer(&["y"]);
    f.ok(&["backups", "delete", "migrate-2026-11-01"]);
    assert!(backup_dirs(&f).is_empty());
    assert!(
        f.klug(&["backups", "delete", "nosuch"])
            .1
            .contains("no backup nosuch")
    );
}

// ---------------------------------------------------------------- identity

#[test]
fn identity_never_touches_the_real_keychain_and_retire_asks() {
    let mut f = fixture();
    // The fake keychain: an old identity per product, plus hoarder's.
    f.fake.identities.borrow_mut().extend([
        ("ply-codesign".to_string(), true),
        ("hoarder-codesign".to_string(), false),
    ]);
    f.outside("ply", "3.12.0");

    // Scratch runs make no certificate.
    let (code, out) = f.klug(&["identity", "create"]);
    assert_eq!(code, 1, "{out}");
    assert!(f.fake.created.borrow().is_empty());
    f.clear_env("KLUG_SCRATCH");

    let out = f.ok(&["identity", "show"]);
    assert!(out.contains("klugutils-codesign: missing"), "{out}");
    // Retire needs the new one first.
    assert_eq!(f.klug(&["identity", "retire"]).0, 1);

    f.ok(&["identity", "create"]);
    assert_eq!(*f.fake.created.borrow(), ["klugutils-codesign"]);
    assert!(f.ok(&["identity", "create"]).contains("already exists"));
    assert_eq!(f.fake.created.borrow().len(), 1);

    // Still signing an installed binary: refused.
    *f.fake.signer.borrow_mut() = "ply-codesign".to_string();
    let out = f.ok(&["identity", "show"]);
    assert!(out.contains("ply-codesign  (signs ~/bin/ply)"), "{out}");
    assert!(out.contains("hoarder-codesign"), "{out}");
    let (code, out) = f.klug(&["identity", "retire"]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("ply-codesign signs ~/bin/ply"), "{out}");
    assert!(f.fake.deleted.borrow().is_empty());

    // Re-signed: it lists them and asks; no keeps them.
    *f.fake.signer.borrow_mut() = "klugutils-codesign".to_string();
    let out = f.ok(&["identity", "retire"]);
    assert!(out.contains("Remove these 2 identities? [y/N]"), "{out}");
    assert!(out.contains("nothing removed"), "{out}");
    assert!(f.fake.deleted.borrow().is_empty());
    f.answer(&["y"]);
    f.ok(&["identity", "retire"]);
    assert_eq!(
        *f.fake.deleted.borrow(),
        ["ply-codesign", "hoarder-codesign"]
    );
    assert!(f.ok(&["identity", "retire"]).contains("nothing to do"));
}

// ---------------------------------------------------------------- cleanup

/// `today` moved by `days` (local, as klug reads the backups' ages).
fn day(days: i64) -> String {
    klug::util::add_days(&klug::util::local_date(), days).unwrap()
}

/// A migrated machine with what `klug cleanup` looks at: the migrate's own
/// backup (today's), one 6 and one 7 days old; klugutils-codesign and two
/// old identities, every binary on the new one; scratch and real Keychain
/// items; Ply's link, kept by the migrate. KLUG_SCRATCH is off (the
/// keychain is the fake's).
fn migrated(f: &mut Fixture) {
    seed(f);
    f.ok(&["migrate", "--allow-untagged"]);
    assert!(is_link(&f.home().join(".ply")));
    let b = root(f).join("backups");
    write(&b.join(format!("migrate-{}", day(-6))).join("x.tar"), "six");
    write(
        &b.join(format!("migrate-{}", day(-7))).join("x.tar"),
        "seven",
    );
    f.fake.identities.borrow_mut().extend([
        ("klugutils-codesign".to_string(), true),
        ("ply-codesign".to_string(), true),
        ("hoarder-codesign".to_string(), false),
    ]);
    *f.fake.signer.borrow_mut() = "klugutils-codesign".to_string();
    f.keychain.borrow_mut().extend([
        (
            "dev.test.ply".to_string(),
            "db-key-0123456789ab".to_string(),
        ),
        (
            "dev.test.ermine".to_string(),
            "db-key-aaaaaaaaaaaa".to_string(),
        ),
        // Not a product's service, and not a scratch account: never offered.
        (
            "other.service".to_string(),
            "db-key-0123456789ab".to_string(),
        ),
        (
            "dev.test.ply".to_string(),
            "db-key-0123456789AB".to_string(),
        ),
    ]);
    f.clear_env("KLUG_SCRATCH");
}

fn backup_names(f: &Fixture) -> Vec<String> {
    backup_dirs(f)
        .iter()
        .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
        .collect()
}

#[test]
fn cleanup_dry_run_lists_every_group_and_changes_nothing() {
    let mut f = fixture();
    migrated(&mut f);
    // plyd from before the move is still running.
    let plyd = f.home().join("bin/ply").display().to_string();
    *f.fake.processes.borrow_mut() = Some(vec![klug::probe::Proc {
        pid: 47053,
        started: 1_794_331_325, // 2026-11-10
        exe: plyd,
    }]);
    let before = tree(root(&f));
    let items = f.keychain.borrow().clone();
    let out = f.ok(&["cleanup", "--dry-run"]);
    let today = day(0);
    for want in [
        format!("remove  migrate-{}  5 B  (7 days old)", day(-7)),
        format!(
            "keep    migrate-{}  3 B  (6 days old; kept until {})",
            day(-6),
            day(1)
        ),
        format!("(made today; kept until {})", day(7)),
        "remove  ply-codesign".to_string(),
        "remove  hoarder-codesign".to_string(),
        "remove  dev.test.ply db-key-0123456789ab".to_string(),
        "remove  dev.test.ermine db-key-aaaaaaaaaaaa".to_string(),
        format!("keep    ~/.ply -> {}", data(&f, "ply").display()),
        format!(
            "ply 47053 started {}, before the migrate; it may still use ~/.ply",
            klug::util::local_day(1_794_331_325)
        ),
        "to remove: 1 backup, 2 certificates, 2 Keychain items".to_string(),
        "klug cleanup --dry-run: nothing was removed".to_string(),
    ] {
        assert!(out.contains(&want), "missing {want:?} ({today}):\n{out}");
    }
    assert!(!out.contains("klugutils-codesign"), "{out}");
    assert!(!out.contains("other.service"), "{out}");
    assert!(!out.contains("db-key-0123456789AB"), "{out}");
    assert!(!out.contains("dev.test.ply db-key\n"), "{out}");
    // Nothing changed: files, registry, keychain, identities.
    assert_eq!(tree(root(&f)), before);
    assert_eq!(*f.keychain.borrow(), items);
    assert!(f.fake.delete_calls.borrow().is_empty());
    assert!(is_link(&f.home().join(".ply")));
}

#[test]
fn cleanup_asks_once_then_removes_what_is_due() {
    let mut f = fixture();
    migrated(&mut f);
    let link = f.home().join(".ply");
    // Enter: nothing.
    let out = f.ok(&["cleanup"]);
    assert!(out.contains("Remove these? [y/N]"), "{out}");
    assert!(out.contains("klug cleanup: nothing removed"), "{out}");
    assert!(f.fake.delete_calls.borrow().is_empty());
    assert_eq!(backup_names(&f).len(), 3);

    // No old process, but plyd says a shell from before still runs.
    f.fake.ply_shells.set(Some(true));
    f.answer(&["y"]);
    let out = f.ok(&["cleanup"]);
    assert!(
        out.contains("Keychain deletes run with dialogs off"),
        "{out}"
    );
    assert!(
        out.contains("shells from before the migrate still run under plyd"),
        "{out}"
    );
    assert!(out.contains("klug cleanup: removed 5 of 5"), "{out}");
    assert_eq!(
        backup_names(&f),
        [
            format!("migrate-{}", day(-6)),
            format!("migrate-{}", day(0))
        ]
    );
    assert_eq!(
        *f.fake.deleted.borrow(),
        ["ply-codesign", "hoarder-codesign"]
    );
    let ids: Vec<String> = f
        .fake
        .identities
        .borrow()
        .iter()
        .map(|(n, _)| n.clone())
        .collect();
    assert_eq!(ids, ["klugutils-codesign"]);
    let left: Vec<(String, String)> = f.keychain.borrow().iter().cloned().collect();
    for gone in [
        ("dev.test.ply", "db-key-0123456789ab"),
        ("dev.test.ermine", "db-key-aaaaaaaaaaaa"),
    ] {
        assert!(
            !left.contains(&(gone.0.to_string(), gone.1.to_string())),
            "{left:?}"
        );
    }
    for kept in [
        ("dev.test.ply", "db-key"),
        ("other.service", "db-key-0123456789ab"),
        ("dev.test.ply", "db-key-0123456789AB"),
    ] {
        assert!(
            left.contains(&(kept.0.to_string(), kept.1.to_string())),
            "{left:?}"
        );
    }
    assert!(is_link(&link));

    // plyd says none is left: the link goes, and update no longer asks.
    f.fake.ply_shells.set(Some(false));
    f.answer(&["y"]);
    let out = f.ok(&["cleanup"]);
    assert!(out.contains("removed the ~/.ply link"), "{out}");
    assert!(!is_link(&link) && !link.exists());
    assert!(data(&f, "ply").join("config.toml").is_file());
    let reg = Registry::open_read(root(&f)).unwrap();
    assert_eq!(reg.machine("ply_link").unwrap().as_deref(), Some("removed"));
    assert!(!f.ok(&["update"]).contains("symlink"));

    // --all: the newer backups too.
    f.answer(&["y"]);
    let out = f.ok(&["cleanup", "--all"]);
    assert!(out.contains("removed 2 of 2"), "{out}");
    assert!(backup_names(&f).is_empty());
    assert!(f.ok(&["cleanup"]).contains("nothing to remove"));
}

#[test]
fn cleanup_keeps_a_certificate_still_signing_and_names_it() {
    let mut f = fixture();
    migrated(&mut f);
    *f.fake.signer.borrow_mut() = "ply-codesign".to_string();
    let out = f.ok(&["cleanup", "--dry-run"]);
    assert!(
        out.contains("keep    ply-codesign: it still signs ~/bin/ply, ~/bin/kludge"),
        "{out}"
    );
    assert!(
        out.contains(
            "keep    hoarder-codesign: not every installed binary is signed by klugutils-codesign yet: ~/bin/ply (ply-codesign), ~/bin/kludge (ply-codesign), ~/bin/issei (ply-codesign) and 4 more"
        ),
        "{out}"
    );
    // klugutils-codesign missing: kept too.
    *f.fake.signer.borrow_mut() = "klugutils-codesign".to_string();
    f.fake
        .identities
        .borrow_mut()
        .retain(|(n, _)| n != "klugutils-codesign");
    let out = f.ok(&["cleanup", "--dry-run"]);
    assert!(
        out.contains("keep    ply-codesign: klugutils-codesign is missing"),
        "{out}"
    );
}

#[test]
fn cleanup_leaves_a_refused_delete_alone_and_names_it() {
    let mut f = fixture();
    migrated(&mut f);
    f.fake.refuse.borrow_mut().extend([
        "ply-codesign".to_string(),
        "dev.test.ply db-key-0123456789ab".to_string(),
    ]);
    f.answer(&["y"]);
    let (code, out) = f.klug(&["cleanup"]);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains("macOS refused 2 deletes without asking"),
        "{out}"
    );
    // No terminal: no password is asked, so no retry.
    assert!(
        out.contains("no terminal, so no password is asked"),
        "{out}"
    );
    assert!(!out.contains("Login keychain password"), "{out}");
    assert!(
        out.contains("left alone: dev.test.ply db-key-0123456789ab"),
        "{out}"
    );
    assert!(out.contains("left alone: ply-codesign"), "{out}");
    assert!(out.contains("removed 3 of 5"), "{out}");
    assert!(f.keychain.borrow().contains(&(
        "dev.test.ply".to_string(),
        "db-key-0123456789ab".to_string()
    )));
}

#[test]
fn cleanup_never_touches_a_real_folder_or_a_link_elsewhere() {
    let mut f = fixture();
    migrated(&mut f);
    let h = f.home().to_path_buf();
    // A real folder at an old path (kludge is back in it) and a link that
    // points outside data/.
    std::fs::create_dir_all(h.join(".kludge")).unwrap();
    write(&h.join(".kludge/kludge.db"), "x");
    std::fs::create_dir_all(h.join("elsewhere")).unwrap();
    std::os::unix::fs::symlink(h.join("elsewhere"), h.join(".yoink")).unwrap();
    f.fake.ply_shells.set(Some(false));
    f.answer(&["y"]);
    let out = f.ok(&["cleanup", "--all"]);
    assert!(!out.contains("~/.kludge"), "{out}");
    assert!(
        out.contains("keep    ~/.yoink -> ~/elsewhere: it does not point into"),
        "{out}"
    );
    assert!(h.join(".kludge/kludge.db").is_file());
    assert!(is_link(&h.join(".yoink")));
    assert!(!is_link(&h.join(".ply")));
}

#[test]
fn cleanup_in_a_scratch_run_or_on_linux_leaves_the_keychain_alone() {
    let mut f = fixture();
    migrated(&mut f);
    f.set_env("KLUG_SCRATCH", "1");
    let out = f.ok(&["cleanup", "--dry-run"]);
    assert!(out.contains("left alone (KLUG_SCRATCH=1)"), "{out}");
    assert!(!out.contains("codesign"), "{out}");
    f.clear_env("KLUG_SCRATCH");
    f.ctx.os = "linux".to_string();
    let out = f.ok(&["cleanup", "--dry-run"]);
    assert!(
        !out.contains("codesign") && !out.contains("Keychain"),
        "{out}"
    );
    assert!(out.contains("the migrate backups"), "{out}");
    assert!(out.contains("the old-folder links"), "{out}");
    assert!(f.fake.delete_calls.borrow().is_empty());
}

#[test]
fn the_cleanup_reminder_comes_at_seven_days_and_migrate_says_when() {
    let f = fixture();
    seed(&f);
    let out = f.ok(&["migrate", "--allow-untagged"]);
    assert!(
        out.contains(&format!("run `klug cleanup` on or after {}", day(7))),
        "{out}"
    );
    assert!(!out.contains("cleanup: the migrate backup is"), "{out}");
    let b = root(&f).join("backups");
    for d in backup_dirs(&f) {
        std::fs::remove_dir_all(d).unwrap();
    }
    write(&b.join(format!("migrate-{}", day(-6))).join("x.tar"), "x");
    assert!(!f.ok(&["status"]).contains("cleanup:"));
    assert!(!f.ok(&["update"]).contains("cleanup:"));
    std::fs::rename(
        b.join(format!("migrate-{}", day(-6))),
        b.join(format!("migrate-{}", day(-8))),
    )
    .unwrap();
    let line = "cleanup: the migrate backup is 8 days old (1 B); `klug cleanup` removes it and the old certificates";
    assert!(f.ok(&["status"]).ends_with(&format!("{line}\n")));
    // update's last line before its ending block (0.8.0: the block is last).
    let out = f.ok(&["update"]);
    assert!(
        out.contains(&format!("{line}\n\n== klug update: the end\n")),
        "{out}"
    );
    assert!(out.ends_with("next: nothing more to do\n"), "{out}");
    assert!(f.ok(&["migrate", "--allow-untagged"]).contains(line));
    // --json stays JSON.
    f.status();
}

// ---------------------------------------------------------------- setup, keyring

/// Linux, on a session bus, with one X server (:1).
fn linux(f: &mut Fixture) {
    f.ctx.os = "linux".to_string();
    f.set_env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent/bus");
    f.set_env("DISPLAY", ":1");
    *f.fake.displays.borrow_mut() = Some(vec![1]);
}

/// megabox before its install (2026-11-27): Ply installed by klug in the
/// new layout; Kludge's and Ermine's data in their old folders with their
/// binaries set aside; nothing of Yoink, Issei, Pluck; Tatami's files
/// there but deselected, like the other six.
fn megabox(f: &Fixture) {
    let h = f.home();
    for t in ["kludge", "issei", "tatami", "ermine", "yoink", "pluck"] {
        f.ok(&["deselect", t]);
    }
    f.ok(&["install", "ply"]);
    write(&h.join(".kludge/kludge.db"), "kludge 5.5.0 plaintext\n");
    write(&h.join(".ermine/config.toml"), "ermine = 3.5\n");
    write(&h.join(".config/tatami/config.toml"), "tatami = 1\n");
    write(&h.join(".config/wm/rc"), "wm\n");
    write(&h.join(".xinitrc"), "exec dwm\n");
}

/// Tatami's files, byte for byte.
fn tatami_files(f: &Fixture) -> Vec<(PathBuf, Vec<u8>)> {
    let h = f.home();
    [".config/tatami/config.toml", ".config/wm/rc", ".xinitrc"]
        .iter()
        .map(|p| (h.join(p), std::fs::read(h.join(p)).unwrap()))
        .collect()
}

fn order_lines(f: &Fixture) -> Vec<String> {
    std::fs::read_to_string(f.home().join("order"))
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect()
}

const FIVE: [&str; 6] = ["setup", "kludge", "ermine", "yoink", "issei", "pluck"];

#[test]
fn setup_on_linux_moves_the_old_folders_before_installing_the_rest() {
    let mut f = fixture();
    // As klug.toml: Pluck requires Kludge and Issei (the table is last).
    f.manifest(&format!(
        "{}requires = {{ kludge = \">=8.8.0\", issei = \">=3.3.0\" }}\n",
        manifest()
    ));
    f.commit("pluck requires kludge and issei");
    linux(&mut f);
    megabox(&f);
    // Their Ply shells kept DISPLAY=:0; only X1 is there.
    f.set_env("DISPLAY", ":0");
    let tatami = tatami_files(&f);

    let out = f.ok(&FIVE);
    assert_eq!(
        order_lines(&f),
        [
            "ply install",
            "kludge migrate",
            "ermine migrate",
            "issei install",
            "yoink install",
            "pluck install"
        ],
        "{out}"
    );
    for want in [
        "== 1. the code",
        "pull: not pulling: main has no upstream branch",
        "release: main at ",
        "selected: kludge ermine yoink issei pluck",
        "display: DISPLAY=:0 has no X server here (no /tmp/.X11-unix/X0); the installers get DISPLAY=:1, the only one",
        "== 2. the plan",
        "migrate: kludge ermine (old folder still there",
        "== 3. the login keyring (kludge ermine issei pluck need it)",
        "login keyring: unlocked",
        "== 4. migrate kludge ermine",
        "== 5. install and upgrade",
        "== 6. status",
        "== 7. verify against setup-20",
        " 0 failures",
        "klug setup: done; every selected product is current",
    ] {
        assert!(out.contains(want), "missing {want:?} in:\n{out}");
    }
    // Kludge moves first: the plan does not also show it as a fresh
    // install "required by pluck".
    let plan = &out[out.find("== 2. the plan").unwrap()..out.find("== 3.").unwrap()];
    assert!(
        plan.contains("klug plan: 3 to install, in this order:\n  1. issei ")
            && !plan.contains("kludge  none"),
        "{plan}"
    );
    // The installers got the display that is there.
    let session = std::fs::read_to_string(f.home().join("session-issei")).unwrap();
    assert!(session.trim_end().ends_with("DISPLAY=:1"), "{session}");
    // Moved, installed, and Tatami (never selected) untouched.
    assert!(data(&f, "kludge").join("kludge.db").is_file());
    assert!(data(&f, "ermine").join("config.toml").is_file());
    assert!(!f.home().join(".kludge").exists());
    assert_eq!(tatami_files(&f), tatami, "{out}");
    assert!(!f.ran("tatami"));
    for t in ["ply", "kludge", "ermine", "yoink", "issei", "pluck"] {
        assert_eq!(f.state(t).0, "ok", "{t}");
    }
    assert_eq!(f.state("tatami").0, "never");

    // Again: nothing to do, quickly; nothing runs, nothing is snapshot.
    let snaps = std::fs::read_dir(root(&f).join("snapshots"))
        .unwrap()
        .count();
    let again = f.ok(&["setup"]);
    assert!(
        again.contains("klug setup: nothing to do: every selected product is current"),
        "{again}"
    );
    assert_eq!(order_lines(&f).len(), 6, "{again}");
    assert_eq!(
        std::fs::read_dir(root(&f).join("snapshots"))
            .unwrap()
            .count(),
        snaps
    );
    let again = f.ok(&["update"]);
    assert!(again.contains("klug update: nothing to do"), "{again}");
    assert_eq!(tatami_files(&f), tatami);
}

#[test]
fn without_the_login_keyring_no_installer_runs_and_klug_keyring_is_named() {
    let mut f = fixture();
    linux(&mut f);
    megabox(&f);
    *f.fake.collection.borrow_mut() = Some(klug::probe::Collection::Missing);
    let before = order_lines(&f);

    let (code, out) = f.klug(&["install", "issei", "pluck"]);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains("klug install: stopped before running any installer: issei pluck keep their store key in the login keyring, and there is none here (no default collection). `./klug keyring` makes or unlocks it"),
        "{out}"
    );
    assert!(
        out.ends_with("\n== klug install: the end\n  issei    not run: the login keyring isn't unlocked\n  pluck    not run: the login keyring isn't unlocked\nnext: ./klug keyring\n"),
        "{out}"
    );
    let (code, out) = f.klug(&["migrate", "kludge", "ermine"]);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains("preflight: kludge ermine keep their store key in the login keyring, and there is none here (no default collection). `./klug keyring` makes or unlocks it"),
        "{out}"
    );
    assert!(out.contains("nothing was changed"), "{out}");
    assert!(out.ends_with("\nnext: ./klug keyring\n"), "{out}");
    // A Yoink with a vault needs it too; one with none doesn't.
    write(&f.home().join(".yoink/vault.yoink"), "vault\n");
    let (code, out) = f.klug(&["migrate", "yoink"]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("yoink keeps its store key"), "{out}");
    std::fs::remove_dir_all(f.home().join(".yoink")).unwrap();

    // setup asks for the password; no answer (Enter) changes nothing.
    let (code, out) = f.klug(&FIVE);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains("the login keyring is not ready: there is none here"),
        "{out}"
    );
    assert!(
        out.contains("klug setup: stopped: the login keyring is not unlocked, so nothing was installed (`./klug keyring` says why). Run `./klug setup` again once it is fixed"),
        "{out}"
    );
    assert!(
        out.contains("\n== klug setup: the end\n  stopped: the login keyring is not unlocked, so nothing was installed (`./klug keyring` says why)\nnext: ./klug keyring\n"),
        "{out}"
    );
    assert!(f.fake.unlocks.borrow().is_empty());
    assert_eq!(order_lines(&f), before, "an installer ran:\n{out}");
    assert!(f.home().join(".kludge/kludge.db").is_file());
    assert!(!data(&f, "kludge").exists());

    // Ply keeps a key file without it: its install goes on.
    std::fs::remove_file(f.home().join("bin/ply")).unwrap();
    f.ok(&["install", "ply"]);
}

#[test]
fn setup_makes_the_keyring_with_the_password_typed_twice_then_installs() {
    let mut f = fixture();
    linux(&mut f);
    megabox(&f);
    *f.fake.collection.borrow_mut() = Some(klug::probe::Collection::Missing);
    f.answer(&["hunter2", "hunter3", "hunter2", "hunter2"]);
    let out = f.ok(&FIVE);
    assert!(
        out.contains("klug keyring: the two did not match; nothing was changed"),
        "{out}"
    );
    assert!(
        out.contains("with one that has your Login keyring made with your login password"),
        "{out}"
    );
    assert!(out.contains("klug keyring: Login is unlocked"), "{out}");
    assert_eq!(*f.fake.unlocks.borrow(), ["hunter2"]);
    // The password is never printed.
    assert!(!out.contains("hunter"), "{out}");
    assert!(out.contains("klug setup: done"), "{out}");
    assert_eq!(f.state("pluck").0, "ok");
}

#[test]
fn klug_keyring_checks_unlocks_and_says_when_the_password_is_wrong() {
    use klug::probe::Collection;
    let mut f = fixture();
    // macOS: nothing to do.
    let out = f.ok(&["keyring"]);
    assert!(
        out.contains("klug keyring: nothing to do on macos"),
        "{out}"
    );
    linux(&mut f);
    let out = f.ok(&["keyring", "--check"]);
    assert!(
        out.contains("login keyring: the default collection is unlocked"),
        "{out}"
    );
    assert!(out.contains("klug keyring: ready"), "{out}");
    let out = f.ok(&["keyring"]);
    assert!(out.contains("nothing to do"), "{out}");
    assert_eq!(f.fake.keyring_reads.get(), 2);

    // Locked, with a Login keyring file: one try each, no second typing.
    *f.fake.collection.borrow_mut() = Some(Collection::Locked);
    *f.fake.keyring_password.borrow_mut() = Some("right".to_string());
    write(&f.home().join(".local/share/keyrings/login.keyring"), "x");
    let (code, out) = f.klug(&["keyring", "--check"]);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains("klug keyring: not ready: it is locked; `./klug keyring` makes or unlocks it"),
        "{out}"
    );
    assert!(f.fake.unlocks.borrow().is_empty());
    f.answer(&["wrong1", "wrong2", "wrong3"]);
    let (code, out) = f.klug(&["keyring"]);
    assert_eq!(code, 1, "{out}");
    assert_eq!(f.fake.unlocks.borrow().len(), 3, "{out}");
    assert!(
        out.contains("that password did not unlock Login: it stays locked; try again"),
        "{out}"
    );
    assert!(
        out.contains("Login is still locked. It takes the password it was made with"),
        "{out}"
    );
    assert!(!out.contains("again: "), "{out}");
    // Bounded: a few seconds of polling per try, never more.
    assert!(f.fake.slept.get() <= 30, "slept {}", f.fake.slept.get());
    f.answer(&["wrong", "right"]);
    let out = f.ok(&["keyring"]);
    assert!(
        out.contains("klug keyring: Login is unlocked (gnome-keyring-daemon, pid 4242)"),
        "{out}"
    );
    assert_eq!(f.fake.unlocks.borrow().len(), 5);

    // An empty password, a dialog up, another Secret Service: nothing runs.
    *f.fake.collection.borrow_mut() = Some(Collection::Locked);
    f.answer(&[""]);
    let (code, out) = f.klug(&["keyring"]);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains("an empty password would leave the keyring unencrypted"),
        "{out}"
    );
    f.fake.prompters.borrow_mut().push(777);
    let (code, out) = f.klug(&["keyring"]);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains("keyring dialog: UP now (gcr-prompter, pid 777)"),
        "{out}"
    );
    assert!(out.contains("answer or cancel it"), "{out}");
    assert_eq!(f.fake.unlocks.borrow().len(), 5);
    f.fake.prompters.borrow_mut().clear();
    // No session bus: nothing to ask.
    f.clear_env("DBUS_SESSION_BUS_ADDRESS");
    let (code, out) = f.klug(&["keyring", "--check"]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("there is no session bus"), "{out}");
}

#[test]
fn a_setup_that_failed_carries_on_when_run_again() {
    let mut f = fixture();
    linux(&mut f);
    megabox(&f);
    f.set_env("FAKE_FAIL", "yoink");
    let (code, out) = f.klug(&FIVE);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("klug: yoink failed"), "{out}");
    assert!(out.contains("not run: pluck"), "{out}");
    assert!(
        out.contains("klug setup: stopped: the install did not finish (the lines above say why). Run `./klug setup` again once it is fixed"),
        "{out}"
    );
    assert!(data(&f, "kludge").is_dir() && data(&f, "ermine").is_dir());
    f.clear_env("FAKE_FAIL");
    let out = f.ok(&["setup"]);
    // The moved two are not moved again; it carries on from yoink (the
    // failed run's yoink line is its installer starting, then failing).
    assert_eq!(
        order_lines(&f)[1..],
        [
            "kludge migrate",
            "ermine migrate",
            "issei install",
            "yoink install",
            "yoink install",
            "pluck install"
        ],
        "{out}"
    );
    assert!(out.contains("klug setup: done"), "{out}");
}

/// megabox: its first migrate (Ply, 2026-11-27) took the snapshot every
/// later migrate verifies against. A change made since outside klug fails
/// that verify although Kludge and Ermine moved; setup goes on (its own
/// verify, against the snapshot it took first, is the one that counts).
#[test]
fn setup_goes_on_when_only_migrates_old_snapshot_differs() {
    let mut f = fixture();
    linux(&mut f);
    megabox(&f);
    write(&data(&f, "ply").join("old-notes.txt"), "notes\n");
    f.ok(&["migrate", "ply"]);
    // Removed by hand since that snapshot: its verify fails on it.
    std::fs::remove_file(data(&f, "ply").join("old-notes.txt")).unwrap();
    let out = f.ok(&FIVE);
    assert!(out.contains("verify found differences"), "{out}");
    assert!(
        out.contains("kludge ermine moved; migrate's verify, against the snapshot its first run took, found differences"),
        "{out}"
    );
    assert!(out.contains("klug setup: done"), "{out}");
    assert_eq!(f.state("pluck").0, "ok");

    // A migrate that failed for real still stops setup.
    let mut g = fixture();
    linux(&mut g);
    megabox(&g);
    g.set_env("FAKE_FAIL", "ermine");
    let (code, out) = g.klug(&FIVE);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains("klug setup: stopped: the migrate did not finish"),
        "{out}"
    );
    assert!(!g.ran("issei"), "{out}");
}
