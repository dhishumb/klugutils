//! Every test injects its environment ([`MapEnv`]) and works in its own
//! scratch folder under the temp dir: none reads the real `$HOME`, the real
//! password database's home, or a Keychain, and none sets a process
//! variable.

use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

/// A fresh folder under the temp dir, removed on drop.
struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Scratch {
        static N: AtomicUsize = AtomicUsize::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let d = std::env::temp_dir().join(format!("klug-paths-{}-{n}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Scratch(d)
    }

    fn mkdir(&self, rel: &str) -> PathBuf {
        let d = self.0.join(rel);
        std::fs::create_dir_all(&d).unwrap();
        d
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn p(s: &str) -> PathBuf {
    PathBuf::from(s)
}

// ---------------------------------------------------------------------------
// Products and the root

#[test]
fn product_names_are_the_folder_names() {
    let names: Vec<_> = Product::ALL.iter().map(|p| p.name()).collect();
    assert_eq!(
        names,
        [
            "ply", "kludge", "issei", "pluck", "ermine", "yoink", "tatami", "earwig"
        ]
    );
}

#[test]
fn root_is_klug_home_else_home_dot_klugutils() {
    let env = MapEnv::new().with_var("HOME", "/h");
    assert_eq!(root_in(&env), Some(p("/h/.klugutils")));
    let env = env.with_var("KLUG_HOME", "/k");
    assert_eq!(root_in(&env), Some(p("/k")));
    // An empty KLUG_HOME is no root; an empty HOME neither.
    let env = MapEnv::new()
        .with_var("HOME", "/h")
        .with_var("KLUG_HOME", "");
    assert_eq!(root_in(&env), Some(p("/h/.klugutils")));
    let env = MapEnv::new().with_var("HOME", "").with_passwd_home("/pw");
    assert_eq!(root_in(&env), None);
    assert_eq!(root_in(&MapEnv::new()), None);
}

#[test]
fn new_dir_is_root_data_name_and_honours_klug_home() {
    let env = MapEnv::new().with_var("HOME", "/h");
    for prod in Product::ALL {
        assert_eq!(
            new_dir_in(&env, prod),
            Some(p("/h/.klugutils/data").join(prod.name()))
        );
    }
    let env = env.with_var("KLUG_HOME", "/k");
    assert_eq!(new_dir_in(&env, Product::Kludge), Some(p("/k/data/kludge")));
}

// ---------------------------------------------------------------------------
// Old folders

#[test]
fn legacy_dirs_with_a_plain_home() {
    let env = MapEnv::new().with_var("HOME", "/h").with_passwd_home("/pw");
    let want = [
        (Product::Ply, Some("/h/.ply")),
        (Product::Kludge, Some("/h/.kludge")),
        (Product::Issei, Some("/h/.config/issei")),
        (Product::Pluck, Some("/h/.pluck")),
        (Product::Ermine, Some("/h/.ermine")),
        (Product::Yoink, Some("/h/.yoink")),
        (Product::Tatami, None),
        // Earwig moves its own old folder (earwig_legacy_dir); klug never
        // holds it back for one.
        (Product::Earwig, None),
    ];
    for (prod, dir) in want {
        assert_eq!(legacy_dir_in(&env, prod), dir.map(p), "{prod:?}");
    }
}

#[test]
fn legacy_dirs_honour_the_xdg_variables_each_product_reads() {
    let env = MapEnv::new()
        .with_var("HOME", "/h")
        .with_var("XDG_DATA_HOME", "/xd")
        .with_var("XDG_CONFIG_HOME", "/xc")
        .with_var("XDG_STATE_HOME", "/xs");
    // Ply reads XDG_DATA_HOME, Issei XDG_CONFIG_HOME; the rest none.
    assert_eq!(legacy_dir_in(&env, Product::Ply), Some(p("/xd/ply")));
    assert_eq!(legacy_dir_in(&env, Product::Issei), Some(p("/xc/issei")));
    assert_eq!(legacy_dir_in(&env, Product::Kludge), Some(p("/h/.kludge")));
    assert_eq!(legacy_dir_in(&env, Product::Pluck), Some(p("/h/.pluck")));
    assert_eq!(legacy_dir_in(&env, Product::Ermine), Some(p("/h/.ermine")));
    assert_eq!(legacy_dir_in(&env, Product::Yoink), Some(p("/h/.yoink")));
    // Empty values count for both (`env::var` / `var_os`), as in Ply and Issei.
    let env = MapEnv::new()
        .with_var("HOME", "/h")
        .with_var("XDG_DATA_HOME", "")
        .with_var("XDG_CONFIG_HOME", "");
    assert_eq!(legacy_dir_in(&env, Product::Ply), Some(p("ply")));
    assert_eq!(legacy_dir_in(&env, Product::Issei), Some(p("issei")));
}

#[test]
fn legacy_dirs_follow_each_products_home_lookup() {
    // `dirs`-style (Kludge, Issei, Pluck): an empty or missing HOME falls
    // back to the password database. Raw `$HOME` (Ply, Ermine, Yoink): an
    // empty one is used as is, a missing one is no folder.
    let empty = MapEnv::new().with_var("HOME", "").with_passwd_home("/pw");
    assert_eq!(
        legacy_dir_in(&empty, Product::Kludge),
        Some(p("/pw/.kludge"))
    );
    assert_eq!(
        legacy_dir_in(&empty, Product::Issei),
        Some(p("/pw/.config/issei"))
    );
    assert_eq!(legacy_dir_in(&empty, Product::Pluck), Some(p("/pw/.pluck")));
    assert_eq!(legacy_dir_in(&empty, Product::Ply), Some(p(".ply")));
    assert_eq!(legacy_dir_in(&empty, Product::Ermine), Some(p(".ermine")));
    assert_eq!(legacy_dir_in(&empty, Product::Yoink), Some(p(".yoink")));
    let unset = MapEnv::new().with_passwd_home("/pw");
    assert_eq!(
        legacy_dir_in(&unset, Product::Kludge),
        Some(p("/pw/.kludge"))
    );
    assert_eq!(legacy_dir_in(&unset, Product::Ply), None);
    assert_eq!(legacy_dir_in(&unset, Product::Ermine), None);
    assert_eq!(legacy_dir_in(&unset, Product::Yoink), None);
    assert_eq!(legacy_dir_in(&MapEnv::new(), Product::Kludge), None);
}

// ---------------------------------------------------------------------------
// Always the new folder

#[test]
fn data_dir_is_the_new_folder_whether_or_not_it_exists() {
    let s = Scratch::new("select");
    let home = s.0.join("home");
    let env = MapEnv::new().with_var("HOME", &home);
    for prod in Product::ALL {
        let new = home.join(".klugutils/data").join(prod.name());
        // Nothing anywhere: the new folder, not made yet.
        assert_eq!(data_dir_in(&env, prod), Some(new.clone()), "{prod:?}");
        assert_eq!(unmigrated_in(&env, prod), None, "{prod:?} fresh");
    }
}

#[test]
fn an_old_folder_alone_is_named_but_never_used() {
    let s = Scratch::new("unmigrated");
    let home = s.0.join("home");
    let env = MapEnv::new().with_var("HOME", &home);
    for prod in Product::ALL.into_iter().filter(|p| *p != Product::Earwig) {
        let old = match prod {
            Product::Tatami => s.mkdir("home/.local/state/tatami"),
            _ => s.mkdir(&format!("home/{}", prod.legacy_home_relative().unwrap())),
        };
        let new = home.join(".klugutils/data").join(prod.name());
        assert_eq!(data_dir_in(&env, prod), Some(new.clone()), "{prod:?}");
        assert_eq!(unmigrated_in(&env, prod), Some(old), "{prod:?}");
        // Both there: the new one, and nothing to say.
        std::fs::create_dir_all(&new).unwrap();
        assert_eq!(data_dir_in(&env, prod), Some(new), "{prod:?} both");
        assert_eq!(unmigrated_in(&env, prod), None, "{prod:?} both");
    }
}

#[test]
fn unmigrated_finds_tatamis_old_config_folder_too() {
    let s = Scratch::new("unmig-tatami");
    let env = MapEnv::new().with_var("HOME", &s.0);
    let old = s.mkdir(".config/tatami");
    assert_eq!(unmigrated_in(&env, Product::Tatami), Some(old));
    assert_eq!(
        tatami_config_dir_in(&env),
        Some(s.0.join(".klugutils/data/tatami/config"))
    );
}

#[test]
fn unmigrated_ignores_a_dangling_compatibility_symlink_and_a_file() {
    let s = Scratch::new("unmig-link");
    let env = MapEnv::new().with_var("HOME", &s.0);
    // `~/.ply` left pointing at a new folder that is gone: nothing to move.
    std::os::unix::fs::symlink(s.0.join(".klugutils/data/ply"), s.0.join(".ply")).unwrap();
    assert_eq!(unmigrated_in(&env, Product::Ply), None);
    std::fs::write(s.0.join(".pluck"), "").unwrap();
    assert_eq!(unmigrated_in(&env, Product::Pluck), None);
    // A file where the new folder should be: still the new path, and the
    // old folder is named (the new one is not a folder).
    let old = s.mkdir(".kludge");
    s.mkdir(".klugutils/data");
    std::fs::write(s.0.join(".klugutils/data/kludge"), "").unwrap();
    assert_eq!(
        data_dir_in(&env, Product::Kludge),
        Some(s.0.join(".klugutils/data/kludge"))
    );
    assert_eq!(unmigrated_in(&env, Product::Kludge), Some(old));
}

#[test]
fn data_dir_honours_klug_home() {
    let s = Scratch::new("klughome");
    let env = MapEnv::new()
        .with_var("HOME", s.0.join("home"))
        .with_var("KLUG_HOME", s.0.join("kh"));
    // `$HOME/.klugutils/data/pluck` is not looked at when KLUG_HOME is set.
    s.mkdir("home/.klugutils/data/pluck");
    let new = s.0.join("kh/data/pluck");
    assert_eq!(data_dir_in(&env, Product::Pluck), Some(new.clone()));
    assert_eq!(
        socket_path_in(&env, Product::Pluck),
        Some(new.join("pluck.sock"))
    );
    // The old folder under $HOME is named while KLUG_HOME's is missing.
    let old = s.mkdir("home/.pluck");
    assert_eq!(unmigrated_in(&env, Product::Pluck), Some(old));
    s.mkdir("kh/data/pluck");
    assert_eq!(data_dir_in(&env, Product::Pluck), Some(new));
    assert_eq!(unmigrated_in(&env, Product::Pluck), None);
}

#[test]
fn no_home_variable_uses_the_passwd_home_where_the_product_did() {
    // Kludge, Issei and Pluck (the `dirs` crates' home) and Tatami's config
    // found their old folder under the password database's home with no
    // $HOME; their new folder is there too. The rest have none.
    let env = MapEnv::new().with_passwd_home("/pw");
    for prod in [Product::Kludge, Product::Issei, Product::Pluck] {
        assert_eq!(
            data_dir_in(&env, prod),
            Some(p("/pw/.klugutils/data").join(prod.name())),
            "{prod:?}"
        );
    }
    assert_eq!(
        tatami_config_dir_in(&env),
        Some(p("/pw/.klugutils/data/tatami/config"))
    );
    for prod in [
        Product::Ply,
        Product::Ermine,
        Product::Yoink,
        Product::Tatami,
    ] {
        assert_eq!(data_dir_in(&env, prod), None, "{prod:?}");
        assert_eq!(unmigrated_in(&env, prod), None, "{prod:?}");
    }
    assert_eq!(tatami_state_dir_in(&env), None);
    assert_eq!(run_dir_in(&env, Product::Ply), None);
    assert_eq!(
        run_dir_in(&env, Product::Kludge),
        Some(p("/pw/.klugutils/data/kludge/run"))
    );
    // An empty $HOME counts as none here.
    let empty = env.clone().with_var("HOME", "");
    assert_eq!(
        data_dir_in(&empty, Product::Issei),
        Some(p("/pw/.klugutils/data/issei"))
    );
    assert_eq!(data_dir_in(&empty, Product::Ply), None);
    // KLUG_HOME still wins over the password database.
    let kh = env.with_var("KLUG_HOME", "/kh");
    assert_eq!(
        data_dir_in(&kh, Product::Kludge),
        Some(p("/kh/data/kludge"))
    );
    assert_eq!(data_dir_in(&MapEnv::new(), Product::Kludge), None);
}

// ---------------------------------------------------------------------------
// Tatami's three folders

#[test]
fn tatami_legacy_config_dir_follows_tatami_config() {
    let s = Scratch::new("tatami-config");
    let home = s.0.join("home");
    let env = MapEnv::new().with_var("HOME", &home);
    assert_eq!(
        tatami_legacy_config_dir_in(&env),
        Some(home.join(".config/tatami"))
    );
    // A non-empty XDG_CONFIG_HOME moves it; an empty one does not.
    let xdg = env.clone().with_var("XDG_CONFIG_HOME", "/xc");
    assert_eq!(tatami_legacy_config_dir_in(&xdg), Some(p("/xc/tatami")));
    let empty = env.clone().with_var("XDG_CONFIG_HOME", "");
    assert_eq!(
        tatami_legacy_config_dir_in(&empty),
        Some(home.join(".config/tatami"))
    );
    // Only ~/.tatami/config.toml: that folder.
    s.mkdir("home/.tatami");
    std::fs::write(home.join(".tatami/config.toml"), "").unwrap();
    assert_eq!(
        tatami_legacy_config_dir_in(&env),
        Some(home.join(".tatami"))
    );
    // Both: the XDG one wins.
    s.mkdir("home/.config/tatami");
    std::fs::write(home.join(".config/tatami/config.toml"), "").unwrap();
    assert_eq!(
        tatami_legacy_config_dir_in(&env),
        Some(home.join(".config/tatami"))
    );
    // `dirs::home_dir`: an empty HOME is the password database's.
    let pw = MapEnv::new().with_var("HOME", "").with_passwd_home("/pw");
    assert_eq!(
        tatami_legacy_config_dir_in(&pw),
        Some(p("/pw/.config/tatami"))
    );
    assert_eq!(tatami_legacy_config_dir_in(&MapEnv::new()), None);
    assert_eq!(
        tatami_legacy_config_dir_in(&MapEnv::new().with_var("XDG_CONFIG_HOME", "/xc")),
        Some(p("/xc/tatami"))
    );
}

#[test]
fn tatami_legacy_state_and_run_dirs() {
    let env = MapEnv::new().with_var("HOME", "/h");
    assert_eq!(
        tatami_legacy_state_dir_in(&env),
        Some(p("/h/.local/state/tatami"))
    );
    assert_eq!(tatami_legacy_run_dir_in(&env), Some(p("/h/.tatami/run")));
    let xdg = env
        .clone()
        .with_var("XDG_STATE_HOME", "/xs")
        .with_var("XDG_RUNTIME_DIR", "/xr");
    assert_eq!(tatami_legacy_state_dir_in(&xdg), Some(p("/xs/tatami")));
    // The old run dir is the folder; XDG_RUNTIME_DIR applies in run_dir.
    assert_eq!(tatami_legacy_run_dir_in(&xdg), Some(p("/h/.tatami/run")));
    assert_eq!(tatami_run_dir_in(&xdg), Some(p("/xr/tatami")));
    assert_eq!(tatami_legacy_state_dir_in(&MapEnv::new()), None);
    assert_eq!(tatami_legacy_run_dir_in(&MapEnv::new()), None);
}

#[test]
fn tatami_new_subfolders_before_and_after_data_tatami_exists() {
    let s = Scratch::new("tatami-new");
    let env = MapEnv::new().with_var("HOME", &s.0);
    let new = s.0.join(".klugutils/data/tatami");
    // The old folders there, the new one not: still the new ones.
    s.mkdir(".config/tatami");
    s.mkdir(".local/state/tatami");
    s.mkdir(".tatami/run");
    assert_eq!(tatami_config_dir_in(&env), Some(new.join("config")));
    assert_eq!(tatami_state_dir_in(&env), Some(new.join("state")));
    assert_eq!(tatami_run_dir_in(&env), Some(new.join("run")));
    s.mkdir(".klugutils/data/tatami");
    assert_eq!(tatami_config_dir_in(&env), Some(new.join("config")));
    assert_eq!(tatami_state_dir_in(&env), Some(new.join("state")));
    assert_eq!(tatami_run_dir_in(&env), Some(new.join("run")));
    assert_eq!(
        socket_path_in(&env, Product::Tatami),
        Some(new.join("run/sock"))
    );
    // XDG_STATE_HOME no longer moves the state.
    let xdg = env.with_var("XDG_STATE_HOME", "/xs");
    assert_eq!(tatami_state_dir_in(&xdg), Some(new.join("state")));
}

// ---------------------------------------------------------------------------
// Sockets

#[test]
fn run_dirs_honour_xdg_runtime_dir_as_each_product_does() {
    let env = MapEnv::new()
        .with_var("HOME", "/h")
        .with_var("XDG_RUNTIME_DIR", "/run/u");
    assert_eq!(
        socket_path_in(&env, Product::Ply),
        Some(p("/run/u/ply/sock"))
    );
    assert_eq!(
        socket_path_in(&env, Product::Kludge),
        Some(p("/run/u/kludge/server.sock"))
    );
    assert_eq!(
        socket_path_in(&env, Product::Tatami),
        Some(p("/run/u/tatami/sock"))
    );
    // An empty value: Kludge ignores it, Ply and Tatami take it.
    let empty = MapEnv::new()
        .with_var("HOME", "/h")
        .with_var("XDG_RUNTIME_DIR", "");
    assert_eq!(socket_path_in(&empty, Product::Ply), Some(p("ply/sock")));
    assert_eq!(
        socket_path_in(&empty, Product::Tatami),
        Some(p("tatami/sock"))
    );
    assert_eq!(
        socket_path_in(&empty, Product::Kludge),
        Some(p("/h/.klugutils/data/kludge/run/server.sock"))
    );
    // No XDG_RUNTIME_DIR: the new folders, whether or not they exist.
    let plain = MapEnv::new().with_var("HOME", "/h");
    assert_eq!(
        socket_path_in(&plain, Product::Ply),
        Some(p("/h/.klugutils/data/ply/run/sock"))
    );
    assert_eq!(
        socket_path_in(&plain, Product::Kludge),
        Some(p("/h/.klugutils/data/kludge/run/server.sock"))
    );
    assert_eq!(
        socket_path_in(&plain, Product::Tatami),
        Some(p("/h/.klugutils/data/tatami/run/sock"))
    );
    assert_eq!(
        socket_path_in(&plain, Product::Pluck),
        Some(p("/h/.klugutils/data/pluck/pluck.sock"))
    );
    // Ply's socket is not moved by XDG_DATA_HOME (its state is).
    let xd = plain.clone().with_var("XDG_DATA_HOME", "/xd");
    assert_eq!(
        socket_path_in(&xd, Product::Ply),
        Some(p("/h/.klugutils/data/ply/run/sock"))
    );
    for prod in [Product::Issei, Product::Ermine, Product::Yoink] {
        assert_eq!(run_dir_in(&env, prod), None);
        assert_eq!(socket_path_in(&env, prod), None);
    }
}

#[test]
fn run_dirs_move_into_the_data_folder() {
    let s = Scratch::new("run");
    let env = MapEnv::new().with_var("HOME", &s.0);
    for (prod, file) in [
        (Product::Ply, "run/sock"),
        (Product::Kludge, "run/server.sock"),
        (Product::Tatami, "run/sock"),
        (Product::Pluck, "pluck.sock"),
    ] {
        let new = s.mkdir(&format!(".klugutils/data/{}", prod.name()));
        assert_eq!(socket_path_in(&env, prod), Some(new.join(file)), "{prod:?}");
        // XDG_RUNTIME_DIR still wins (the scratch tests set it).
        if prod != Product::Pluck {
            let xdg = env.clone().with_var("XDG_RUNTIME_DIR", "/xr");
            assert_eq!(
                run_dir_in(&xdg, prod),
                Some(p("/xr").join(prod.name())),
                "{prod:?}"
            );
        }
    }
}

#[test]
fn new_layout_sockets_fit_macos_with_a_long_home() {
    // `/Users/<40 characters>`, longer than the plan's 40-character home.
    let home = format!("/Users/{}", "u".repeat(40));
    let env = MapEnv::new().with_var("HOME", &home);
    for prod in [
        Product::Ply,
        Product::Kludge,
        Product::Tatami,
        Product::Pluck,
    ] {
        let new = new_dir_in(&env, prod).unwrap();
        let sock = match prod {
            Product::Pluck => new.join(prod.socket_file().unwrap()),
            _ => new.join("run").join(prod.socket_file().unwrap()),
        };
        let len = sock.as_os_str().len();
        // Strictly less: `bind` appends a NUL.
        assert!(len < SUN_PATH_MAX_MACOS, "{prod:?}: {len} bytes, {sock:?}");
    }
    let kludge = new_dir_in(&env, Product::Kludge)
        .unwrap()
        .join("run/server.sock");
    assert_eq!(kludge.as_os_str().len(), 86, "{kludge:?}");
}

// ---------------------------------------------------------------------------
// The Keychain rule

/// A password-database home with each product's old folder made.
fn real_home(s: &Scratch) -> PathBuf {
    for rel in [
        ".ply",
        ".kludge",
        ".config/issei",
        ".pluck",
        ".ermine",
        ".yoink",
    ] {
        s.mkdir(&format!("home/{rel}"));
    }
    s.0.join("home")
}

const KEYCHAIN_PRODUCTS: [Product; 5] = [
    Product::Ply,
    Product::Kludge,
    Product::Issei,
    Product::Pluck,
    Product::Ermine,
];

#[test]
fn real_for_the_old_and_new_folder_under_the_passwd_home() {
    let s = Scratch::new("real");
    let home = real_home(&s);
    let env = MapEnv::new().with_passwd_home(&home);
    for prod in KEYCHAIN_PRODUCTS {
        let old = home.join(prod.legacy_home_relative().unwrap());
        assert!(is_real_dir_in(&env, prod, &old, false), "{prod:?} old");
        // Through a path that is not canonical.
        let dotted = old.join(".");
        assert!(
            is_real_dir_in(&env, prod, &dotted, false),
            "{prod:?} dotted"
        );
        let new = home.join(".klugutils/data").join(prod.name());
        assert!(
            is_real_dir_in(&env, prod, &new, false),
            "{prod:?} new, not made yet"
        );
        std::fs::create_dir_all(&new).unwrap();
        assert!(is_real_dir_in(&env, prod, &new, false), "{prod:?} new");
        assert_eq!(key_account_in(&env, prod, "db-key", &new, false), "db-key");
        assert_eq!(key_account_in(&env, prod, "db-key", &old, false), "db-key");
        // Another product's folder is not this one's.
        let other = if prod == Product::Ply {
            Product::Kludge
        } else {
            Product::Ply
        };
        let theirs = home.join(other.legacy_home_relative().unwrap());
        assert!(!is_real_dir_in(&env, prod, &theirs, false), "{prod:?}");
    }
    // Ermine's cookie key follows the same rule.
    let new = home.join(".klugutils/data/ermine");
    assert_eq!(
        key_account_in(&env, Product::Ermine, "cookies", &new, false),
        "cookies"
    );
}

#[test]
fn ply_compatibility_symlink_is_the_real_folder() {
    // `~/.ply -> ~/.klugutils/data/ply` after Ply's --migrate.
    let s = Scratch::new("symlink");
    let home = s.0.join("home");
    let new = s.mkdir("home/.klugutils/data/ply");
    std::os::unix::fs::symlink(&new, home.join(".ply")).unwrap();
    let env = MapEnv::new().with_passwd_home(&home);
    assert!(is_real_dir_in(
        &env,
        Product::Ply,
        &home.join(".ply"),
        false
    ));
    assert!(is_real_dir_in(&env, Product::Ply, &new, false));
}

#[test]
fn never_real_with_an_override_or_klug_home() {
    let s = Scratch::new("override");
    let home = real_home(&s);
    let env = MapEnv::new().with_passwd_home(&home);
    let kh = env.clone().with_var("KLUG_HOME", s.0.join("kh"));
    let kh_empty = env.clone().with_var("KLUG_HOME", "");
    for prod in KEYCHAIN_PRODUCTS {
        let old = home.join(prod.legacy_home_relative().unwrap());
        let new = home.join(".klugutils/data").join(prod.name());
        for dir in [&old, &new] {
            assert!(!is_real_dir_in(&env, prod, dir, true), "{prod:?} {dir:?}");
            assert!(!is_real_dir_in(&kh, prod, dir, false), "{prod:?} {dir:?}");
            assert!(
                !is_real_dir_in(&kh_empty, prod, dir, false),
                "{prod:?} {dir:?}"
            );
            let acct = key_account_in(&env, prod, "db-key", dir, true);
            assert_eq!(acct, hashed_account("db-key", &canonical(dir)));
        }
    }
}

#[test]
fn never_real_for_a_scratch_folder_or_a_scratch_home() {
    let s = Scratch::new("scratch");
    let home = real_home(&s);
    let scratch_home = s.mkdir("scratch-home");
    // HOME and XDG variables point at the scratch home: still not real.
    let env = MapEnv::new()
        .with_passwd_home(&home)
        .with_var("HOME", &scratch_home)
        .with_var("XDG_CONFIG_HOME", scratch_home.join(".config"))
        .with_var("XDG_DATA_HOME", &scratch_home);
    for prod in KEYCHAIN_PRODUCTS {
        let dir = s.mkdir(&format!(
            "scratch-home/{}",
            prod.legacy_home_relative().unwrap()
        ));
        assert!(!is_real_dir_in(&env, prod, &dir, false), "{prod:?}");
        let new = s.mkdir(&format!("scratch-home/.klugutils/data/{}", prod.name()));
        assert!(!is_real_dir_in(&env, prod, &new, false), "{prod:?}");
        // data_dir finds the scratch one, and it gets a hashed account.
        assert_eq!(data_dir_in(&env, prod), Some(new.clone()));
        let acct = key_account_in(&env, prod, "db-key", &new, false);
        assert!(acct.starts_with("db-key-") && acct.len() == 19, "{acct}");
    }
    // An XDG_CONFIG_HOME under the real home is still not Issei's real folder:
    // only `<passwd home>/.config/issei` is (as today).
    let xdg = s.mkdir("home/xdg/issei");
    assert!(!is_real_dir_in(&env, Product::Issei, &xdg, false));
    // No password database home: never real.
    let none = MapEnv::new();
    assert!(!is_real_dir_in(
        &none,
        Product::Ply,
        &home.join(".ply"),
        false
    ));
    // Tatami and Yoink: only the new folder has a rule, and nobody files a key.
    let pw = MapEnv::new().with_passwd_home(&home);
    assert!(is_real_dir_in(
        &pw,
        Product::Yoink,
        &home.join(".yoink"),
        false
    ));
    assert!(!is_real_dir_in(
        &pw,
        Product::Tatami,
        &home.join(".tatami"),
        false
    ));
}

#[test]
fn hashed_account_matches_the_products_vectors() {
    // Kludge's test (kludge-storage/src/key.rs): sha256("/tmp/scratch/.kludge")[..6].
    assert_eq!(
        hashed_account("db-key", Path::new("/tmp/scratch/.kludge")),
        "db-key-ca6e41c63238"
    );
    // Computed independently: printf %s <path> | shasum -a 256 | cut -c1-12.
    let vectors = [
        ("/tmp/pk", "f84451f77144"),
        ("/Users/someone/.ply", "678ed452b615"),
        ("/Users/someone/.config/issei", "c717ce12556f"),
        ("/Users/someone/.klugutils/data/ermine", "1c027c626f66"),
        ("/private/tmp/klug-paths-vector", "a0431578cc94"),
    ];
    for (path, hex) in vectors {
        assert_eq!(
            hashed_account("db-key", Path::new(path)),
            format!("db-key-{hex}")
        );
        assert_eq!(
            hashed_account("cookies", Path::new(path)),
            format!("cookies-{hex}")
        );
    }
}

/// Each product's account function as it is today, copied with its real
/// home (or `$HOME` for Pluck) passed in instead of looked up.
mod today {
    use sha2::{Digest, Sha256};
    use std::path::{Path, PathBuf};

    fn hex6(p: &Path) -> String {
        let d = Sha256::digest(p.as_os_str().as_encoded_bytes());
        d.iter().take(6).map(|b| format!("{b:02x}")).collect()
    }

    /// products/ply/crates/ply-daemon/src/keystore.rs `account_for`.
    pub fn ply(state_dir: &Path, real_home: Option<&Path>, ply_state_dir_set: bool) -> String {
        let canon = std::fs::canonicalize(state_dir).unwrap_or_else(|_| state_dir.to_path_buf());
        let default = real_home
            .map(|h| h.join(".ply"))
            .and_then(|d| std::fs::canonicalize(d).ok());
        if !ply_state_dir_set && default.as_deref() == Some(canon.as_path()) {
            return "db-key".into();
        }
        format!("db-key-{}", hex6(&canon))
    }

    /// products/kludge/crates/kludge-storage/src/key.rs `account_for` (given
    /// the data dir, not the db file) and `keychain_account`.
    pub fn kludge(dir: &Path, real_home: Option<&Path>) -> String {
        let canonical = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        let default = real_home.map(|h| canonical(&h.join(".kludge")));
        let dir = canonical(dir);
        if default.as_deref() == Some(dir.as_path()) {
            return "db-key".into();
        }
        format!("db-key-{}", hex6(&dir))
    }

    /// products/issei/src/db/key.rs `account_for` (ring's SHA-256 there).
    pub fn issei(root: &Path, real_home: Option<&Path>) -> String {
        let canon = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
        let is_real = real_home
            .map(|h| h.join(".config").join("issei"))
            .map(|r| std::fs::canonicalize(&r).unwrap_or(r))
            .is_some_and(|r| r == canon);
        if is_real {
            return "db-key".into();
        }
        format!("db-key-{}", hex6(&canon))
    }

    /// products/pluck/src/paths.rs `key_account` / `dir_tag`; its default
    /// is `$HOME/.pluck` (the `directories` home), not the passwd one.
    pub fn pluck(dir: &Path, home: Option<&Path>) -> String {
        let canon = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
        let default = home
            .map(|h| h.join(".pluck"))
            .map(|d| std::fs::canonicalize(&d).unwrap_or(d));
        if default.as_deref() == Some(canon.as_path()) {
            return "db-key".into();
        }
        format!("db-key-{}", hex6(&canon))
    }

    /// products/ermine/crates/ermine-app/src/store.rs `named_account`.
    pub fn ermine(base: &str, dir: &Path, real_home: Option<&Path>) -> String {
        let real: Option<PathBuf> = real_home.map(|h| h.join(".ermine"));
        let canon = super::canonical(dir);
        if real.is_some_and(|r| super::canonical(&r) == canon) {
            return base.to_string();
        }
        format!("{base}-{}", hex6(&canon))
    }
}

#[test]
fn key_account_equals_each_products_function_today() {
    let s = Scratch::new("equiv");
    let home = real_home(&s);
    let env = MapEnv::new().with_passwd_home(&home);
    let scratch = s.mkdir("elsewhere/data");
    let nested = s.mkdir("elsewhere/data/deeper");
    let link = s.0.join("link-to-elsewhere");
    std::os::unix::fs::symlink(&scratch, &link).unwrap();
    // The temp dir is a symlink on macOS (/var -> /private/var): `home` as
    // given is not canonical, which every rule must see through.
    let mut dirs: Vec<PathBuf> = vec![scratch.clone(), nested, link, std::env::temp_dir()];
    for rel in [".ply", ".kludge", ".config/issei", ".pluck", ".ermine"] {
        dirs.push(home.join(rel));
        dirs.push(home.join(rel).join("."));
    }
    let h = Some(home.as_path());
    for dir in &dirs {
        let ours = |prod| key_account_in(&env, prod, "db-key", dir, false);
        assert_eq!(ours(Product::Ply), today::ply(dir, h, false), "ply {dir:?}");
        assert_eq!(
            ours(Product::Kludge),
            today::kludge(dir, h),
            "kludge {dir:?}"
        );
        assert_eq!(ours(Product::Issei), today::issei(dir, h), "issei {dir:?}");
        assert_eq!(ours(Product::Pluck), today::pluck(dir, h), "pluck {dir:?}");
        assert_eq!(
            ours(Product::Ermine),
            today::ermine("db-key", dir, h),
            "ermine {dir:?}"
        );
        assert_eq!(
            key_account_in(&env, Product::Ermine, "cookies", dir, false),
            today::ermine("cookies", dir, h),
            "ermine cookies {dir:?}"
        );
        // PLY_STATE_DIR set: Ply's own override, hashed either way.
        assert_eq!(
            key_account_in(&env, Product::Ply, "db-key", dir, true),
            today::ply(dir, h, true),
            "ply override {dir:?}"
        );
    }
    // The real old folders really are `db-key` in both.
    assert_eq!(today::kludge(&home.join(".kludge"), h), "db-key");
    assert_eq!(
        key_account_in(
            &env,
            Product::Kludge,
            "db-key",
            &home.join(".kludge"),
            false
        ),
        "db-key"
    );
}

#[test]
fn a_folder_not_made_yet_hashes_as_ermine_does() {
    let s = Scratch::new("later");
    let home = real_home(&s);
    let env = MapEnv::new().with_passwd_home(&home);
    // Under a parent that is already canonical, all five agree.
    let parent = canonical(&s.0);
    let later = parent.join("not-yet");
    let h = Some(home.as_path());
    let ours = key_account_in(&env, Product::Kludge, "db-key", &later, false);
    assert_eq!(ours, today::kludge(&later, h));
    assert_eq!(ours, today::ply(&later, h, false));
    assert_eq!(ours, today::ermine("db-key", &later, h));
    // And it keeps that account once the folder is made.
    std::fs::create_dir(&later).unwrap();
    assert_eq!(
        ours,
        key_account_in(&env, Product::Kludge, "db-key", &later, false)
    );
    // Through a symlinked parent (the macOS temp dir), Ermine's canonical
    // resolves the parent; the other four would hash the path as given
    // until the folder exists. klug-paths follows Ermine: stable.
    let link = s.0.join("link");
    std::os::unix::fs::symlink(&parent, &link).unwrap();
    let via_link = link.join("also-not-yet");
    let before = key_account_in(&env, Product::Ply, "db-key", &via_link, false);
    assert_eq!(before, today::ermine("db-key", &via_link, h));
    assert_eq!(
        before,
        hashed_account("db-key", &parent.join("also-not-yet"))
    );
    std::fs::create_dir(parent.join("also-not-yet")).unwrap();
    assert_eq!(
        before,
        key_account_in(&env, Product::Ply, "db-key", &via_link, false)
    );
    assert_eq!(before, today::ply(&via_link, h, false));
}

#[test]
fn canonical_resolves_existing_ancestors() {
    let s = Scratch::new("canon");
    let real = std::fs::canonicalize(&s.0).unwrap();
    assert_eq!(canonical(&s.0), real);
    assert_eq!(canonical(&s.0.join("a/b")), real.join("a/b"));
    assert_eq!(canonical(Path::new("/")), p("/"));
    let rel = canonical(Path::new("klug-paths-relative-not-there"));
    assert!(rel.is_absolute(), "{rel:?}");
}

// ---------------------------------------------------------------------------
// The recovery recipient

#[test]
fn recovery_pub_is_the_new_file_only() {
    let s = Scratch::new("recovery");
    let env = MapEnv::new().with_var("HOME", &s.0);
    let old = s.0.join(".config/dhishumb/recovery.pub");
    let new = s.0.join(".klugutils/recovery.pub");
    assert_eq!(legacy_recovery_pub_in(&env), Some(old.clone()));
    // Nothing anywhere: the new path, not made yet.
    assert_eq!(recovery_pub_in(&env), Some(new.clone()));
    // Only the old file there: still the new path (klug check copies it).
    s.mkdir(".config/dhishumb");
    std::fs::write(&old, "age1old\n").unwrap();
    assert_eq!(recovery_pub_in(&env), Some(new.clone()));
    std::fs::create_dir_all(new.parent().unwrap()).unwrap();
    std::fs::write(&new, "age1new\n").unwrap();
    assert_eq!(recovery_pub_in(&env), Some(new));
    // KLUG_HOME moves the new one; the old stays under HOME.
    let kh = env.clone().with_var("KLUG_HOME", s.0.join("kh"));
    assert_eq!(recovery_pub_in(&kh), Some(s.0.join("kh/recovery.pub")));
    assert_eq!(legacy_recovery_pub_in(&kh), Some(old));
    // No HOME: nothing.
    assert_eq!(
        recovery_pub_in(&MapEnv::new().with_passwd_home("/pw")),
        None
    );
}

#[test]
fn system_env_reads_the_process() {
    // Read-only: the real environment is only compared, never changed.
    assert_eq!(System.var_os("PATH"), std::env::var_os("PATH"));
    #[cfg(unix)]
    assert!(System.passwd_home().is_some_and(|h| h.is_absolute()));
}

// ---------------------------------------------------------------------------
// Earwig

#[test]
fn earwig_lives_in_data_earwig_and_its_old_folder_never_holds_it_back() {
    let s = Scratch::new("earwig");
    let home = s.0.join("home");
    let env = MapEnv::new().with_var("HOME", &home);
    let new = home.join(".klugutils/data/earwig");
    assert_eq!(data_dir_in(&env, Product::Earwig), Some(new.clone()));
    let old = if cfg!(target_os = "macos") {
        s.mkdir("home/Library/Application Support/earwig")
    } else {
        s.mkdir("home/.local/share/earwig")
    };
    assert_eq!(earwig_legacy_dir_in(&env), Some(old));
    // klug's rule for old folders does not apply: Earwig moves its own.
    assert_eq!(legacy_dir_in(&env, Product::Earwig), None);
    assert_eq!(unmigrated_in(&env, Product::Earwig), None);
    assert_eq!(run_dir_in(&env, Product::Earwig), None);
    assert_eq!(socket_path_in(&env, Product::Earwig), None);
    assert_eq!(Product::Earwig.legacy_home_relative(), None);
    // KLUG_HOME moves it; no HOME, no old folder.
    let env = env.with_var("KLUG_HOME", "/k");
    assert_eq!(
        data_dir_in(&env, Product::Earwig),
        Some(p("/k/data/earwig"))
    );
    assert_eq!(earwig_legacy_dir_in(&MapEnv::new()), None);
    if !cfg!(target_os = "macos") {
        let x = MapEnv::new()
            .with_var("HOME", "/h")
            .with_var("XDG_DATA_HOME", "/xd");
        assert_eq!(earwig_legacy_dir_in(&x), Some(p("/xd/earwig")));
    }
}
