//! 8.8.0 (klug migrate, docs/plans/klug-migrate.md in klugutils): the
//! config's paths follow the data dir when it moves.
//!
//! `klug migrate` (`scripts/install.sh --migrate`) renames `~/.kludge` to
//! `~/.klugutils/data/kludge`, `models/` with it. A config document may
//! name a path under the old folder - the bundled embedder's
//! `[router.embeddings.bundled] model_dir` (the ONNX model `kludge
//! fetch-models` unpacks) or the local model's `[router.local] path` -
//! which then points nowhere. So whenever the store is opened from one of
//! the two folders ([`Folders::for_store`]; the server's start and a
//! `kludge config` command with no server, through
//! `config_hub::prepare_store`), a path under the *other* folder that does
//! not exist is rewritten to the same path under this one
//! ([`move_paths`]): in `config` and every `profile:<name>` overlay,
//! through `ConfigStore::save` (the old text stays in the history), the
//! rest of the document untouched (`toml_edit`: comments and order kept),
//! `~/` kept when the path was written with it.
//!
//! The rule is symmetric, so it also undoes itself: when a failed migrate
//! renames the folder back, the next opener puts the paths back
//! (`install.sh` runs `kludge config list` for that before it restores the
//! previous binary, which knows nothing of this). A path whose target
//! exists is never touched, nor one under neither folder.

use std::path::{Path, PathBuf};

use kludge_storage::{ConfigStore, doc};
use klug_paths::{Env, Product};

/// The config keys holding a path that may point into the data dir.
pub(crate) const MOVED_KEYS: [&[&str]; 2] = [
    &["router", "embeddings", "bundled", "model_dir"],
    &["router", "local", "path"],
];

/// The store's data dir and the other one, when the store is in one of
/// Kludge's two default folders.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Folders {
    /// The folder the store is in: `~/.kludge` or `~/.klugutils/data/kludge`.
    pub here: PathBuf,
    /// The other of the two.
    pub other: PathBuf,
    /// `$HOME`, for a `~/` path (as `kludge_config`'s tilde expansion reads it).
    pub home: Option<PathBuf>,
}

impl Folders {
    /// The two folders for a store in `data_dir`; `None` when that is
    /// neither the old nor the new default folder (a scratch
    /// `$KLUDGE_DB_PATH`'s, say - the caller passes none then anyway).
    pub(crate) fn for_store(data_dir: &Path) -> Option<Folders> {
        Self::for_store_in(&klug_paths::System, data_dir)
    }

    /// [`Folders::for_store`] with the environment given.
    pub(crate) fn for_store_in(env: &dyn Env, data_dir: &Path) -> Option<Folders> {
        let legacy = klug_paths::legacy_dir_in(env, Product::Kludge)?;
        let new = klug_paths::new_dir_in(env, Product::Kludge)?;
        let here = klug_paths::canonical(data_dir);
        let home = env
            .var_os("HOME")
            .filter(|h| !h.is_empty())
            .map(PathBuf::from);
        if here == klug_paths::canonical(&new) {
            Some(Folders {
                here: new,
                other: legacy,
                home,
            })
        } else if here == klug_paths::canonical(&legacy) {
            Some(Folders {
                here: legacy,
                other: new,
                home,
            })
        } else {
            None
        }
    }
}

/// `raw` (a configured path) moved from `f.other` to `f.here`, written
/// with `~/` when it was and the new path is under the home; `None` when
/// it is empty, not under `f.other`, or exists where it points.
pub(crate) fn moved_path(raw: &str, f: &Folders) -> Option<String> {
    let t = raw.trim();
    if t.is_empty() {
        return None;
    }
    let tilde = t.strip_prefix("~/");
    let abs = match (tilde, &f.home) {
        (Some(rest), Some(home)) => home.join(rest),
        (Some(_), None) => return None,
        (None, _) => PathBuf::from(t),
    };
    let rest = abs.strip_prefix(&f.other).ok()?;
    if abs.exists() {
        return None;
    }
    let to = if rest.as_os_str().is_empty() {
        f.here.clone()
    } else {
        f.here.join(rest)
    };
    let under_home = tilde
        .and(f.home.as_deref())
        .and_then(|h| to.strip_prefix(h).ok());
    Some(match under_home {
        Some(r) => format!("~/{}", r.display()),
        None => to.display().to_string(),
    })
}

/// `text` with every [`MOVED_KEYS`] path moved ([`moved_path`]), and one
/// `key: from -> to` note per change; `None` when nothing moves or the
/// text does not parse.
pub(crate) fn rewrite_doc(text: &str, f: &Folders) -> Option<(String, Vec<String>)> {
    let mut doc: toml_edit::DocumentMut = text.parse().ok()?;
    let mut notes = Vec::new();
    for key in MOVED_KEYS {
        let Some(v) = value_at(&mut doc, key) else {
            continue;
        };
        let Some(raw) = v.as_str().map(str::to_string) else {
            continue;
        };
        let Some(to) = moved_path(&raw, f) else {
            continue;
        };
        let decor = v.decor().clone();
        *v = toml_edit::Value::from(to.as_str());
        *v.decor_mut() = decor;
        notes.push(format!("{}: {raw} -> {to}", key.join(".")));
    }
    (!notes.is_empty()).then(|| (doc.to_string(), notes))
}

/// The value at `key` (tables, dotted keys or inline tables alike); the
/// document unchanged when it has none (`Item::get_mut` inserts a missing
/// key, so the path is probed with `get` first).
fn value_at<'a>(
    doc: &'a mut toml_edit::DocumentMut,
    key: &[&str],
) -> Option<&'a mut toml_edit::Value> {
    let mut probe = doc.as_item();
    for k in key {
        probe = probe.get(*k)?;
    }
    probe.as_value()?;
    let mut item = doc.as_item_mut();
    for k in key {
        item = item.get_mut(*k)?;
    }
    item.as_value_mut()
}

/// Rewrite the paths of `config` and every `profile:<name>` overlay in
/// `store` for the data dir now being `f.here` ([`rewrite_doc`]); one log
/// line per moved path (`config: config: moved with the data dir:
/// router.embeddings.bundled.model_dir: ~/.kludge/models ->
/// ~/.klugutils/data/kludge/models`) or failure. Nothing to move: no
/// line, no write.
pub(crate) fn move_paths(store: &ConfigStore, f: &Folders) -> Vec<String> {
    let rows = match store.load_all() {
        Ok(r) => r,
        Err(e) => {
            return vec![format!(
                "config: paths after a data-dir move not checked: {e}"
            )];
        }
    };
    let mut names: Vec<&String> = rows
        .keys()
        .filter(|n| n.as_str() == doc::CONFIG || n.starts_with(doc::PROFILE_PREFIX))
        .collect();
    names.sort();
    let mut lines = Vec::new();
    for name in names {
        let Some((text, notes)) = rewrite_doc(&rows[name], f) else {
            continue;
        };
        match store.save(name, &text) {
            Ok(()) => lines.extend(
                notes
                    .iter()
                    .map(|n| format!("config: {name}: moved with the data dir: {n}")),
            ),
            Err(e) => lines.push(format!(
                "config: {name}: the paths moved with the data dir were not saved: {e}"
            )),
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A scratch root (its real path: `/tmp` is `/private/tmp` on macOS).
    fn root(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("kludge-data-move-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::canonicalize(&d).unwrap()
    }

    fn forward(home: &Path) -> Folders {
        Folders {
            here: home.join(".klugutils/data/kludge"),
            other: home.join(".kludge"),
            home: Some(home.to_path_buf()),
        }
    }

    fn back(home: &Path) -> Folders {
        let f = forward(home);
        Folders {
            here: f.other,
            other: f.here,
            home: f.home,
        }
    }

    /// A fake bundled model: the files `kludge fetch-models` unpacks
    /// (`model.onnx` is all the embedder's construction checks).
    fn fake_model(models: &Path) {
        let m = models.join("bge-small-en-v1.5");
        std::fs::create_dir_all(&m).unwrap();
        for f in [
            "model.onnx",
            "tokenizer.json",
            "tokenizer_config.json",
            "special_tokens_map.json",
        ] {
            std::fs::write(m.join(f), b"not a real model").unwrap();
        }
        std::fs::write(m.join("config.json"), br#"{"hidden_size": 384}"#).unwrap();
    }

    #[test]
    fn a_path_under_the_other_folder_moves_and_back() {
        let home = Path::new("/nonexistent/home/u");
        let f = forward(home);
        assert_eq!(
            moved_path("~/.kludge/models", &f).as_deref(),
            Some("~/.klugutils/data/kludge/models")
        );
        assert_eq!(
            moved_path("/nonexistent/home/u/.kludge/models/", &f).as_deref(),
            Some("/nonexistent/home/u/.klugutils/data/kludge/models")
        );
        assert_eq!(
            moved_path("~/.kludge", &f).as_deref(),
            Some("~/.klugutils/data/kludge")
        );
        let b = back(home);
        assert_eq!(
            moved_path("~/.klugutils/data/kludge/models", &b).as_deref(),
            Some("~/.kludge/models")
        );
        assert_eq!(
            moved_path(
                "/nonexistent/home/u/.klugutils/data/kludge/models/llm/m/model.gguf",
                &b
            )
            .as_deref(),
            Some("/nonexistent/home/u/.kludge/models/llm/m/model.gguf")
        );
        // Not under the other folder, or nothing: left alone.
        for raw in [
            "",
            "  ",
            "/opt/models",
            "~/models",
            "~/.kludgex/models",
            "/nonexistent/home/u/.klugutils/data/kludge/models",
        ] {
            assert_eq!(moved_path(raw, &f), None, "{raw:?}");
        }
        // A `~/` path with no home to expand it: left alone.
        let no_home = Folders { home: None, ..f };
        assert_eq!(moved_path("~/.kludge/models", &no_home), None);
    }

    #[test]
    fn a_path_that_still_exists_is_left_alone() {
        let r = root("exists");
        std::fs::create_dir_all(r.join(".kludge/models")).unwrap();
        let raw = r.join(".kludge/models").display().to_string();
        assert_eq!(moved_path(&raw, &forward(&r)), None);
        let _ = std::fs::remove_dir_all(&r);
    }

    /// The rest of the document - comments, order, other keys, a dotted
    /// or inline form - is kept byte for byte.
    #[test]
    fn the_rewrite_keeps_the_rest_of_the_document() {
        let home = Path::new("/nonexistent/home/u");
        let text = "# my config\n\
                    [router.embeddings]\n\
                    backend = \"bundled\"   # in process\n\
                    model = \"bge-small-en-v1.5\"\n\
                    \n\
                    [router.embeddings.bundled]\n\
                    model_dir = \"~/.kludge/models\"  # fetched by hand\n\
                    sha256 = \"\"\n\
                    \n\
                    [router.local]\n\
                    path = '/nonexistent/home/u/.kludge/models/llm/x/model.gguf'\n\
                    model = \"x\"\n";
        let (out, notes) = rewrite_doc(text, &forward(home)).unwrap();
        assert_eq!(
            out,
            text.replace(
                "model_dir = \"~/.kludge/models\"",
                "model_dir = \"~/.klugutils/data/kludge/models\""
            )
            .replace(
                "path = '/nonexistent/home/u/.kludge/models/llm/x/model.gguf'",
                "path = \"/nonexistent/home/u/.klugutils/data/kludge/models/llm/x/model.gguf\""
            )
        );
        assert_eq!(
            notes,
            vec![
                "router.embeddings.bundled.model_dir: ~/.kludge/models -> ~/.klugutils/data/kludge/models".to_string(),
                "router.local.path: /nonexistent/home/u/.kludge/models/llm/x/model.gguf -> /nonexistent/home/u/.klugutils/data/kludge/models/llm/x/model.gguf".to_string(),
            ]
        );
        // And back: the `~/` value exactly as it was.
        let (again, _) = rewrite_doc(&out, &back(home)).unwrap();
        assert!(again.contains("model_dir = \"~/.kludge/models\"  # fetched by hand\n"));
        // Dotted and inline forms.
        let dotted = "router.embeddings.bundled.model_dir = \"~/.kludge/m\"\n";
        assert_eq!(
            rewrite_doc(dotted, &forward(home)).unwrap().0,
            "router.embeddings.bundled.model_dir = \"~/.klugutils/data/kludge/m\"\n"
        );
        let inline =
            "[router.embeddings]\nbundled = { model_dir = \"~/.kludge/m\", sha256 = \"\" }\n";
        assert_eq!(
            rewrite_doc(inline, &forward(home)).unwrap().0,
            "[router.embeddings]\nbundled = { model_dir = \"~/.klugutils/data/kludge/m\", sha256 = \"\" }\n"
        );
        // Nothing to move, or not TOML: no rewrite.
        assert_eq!(
            rewrite_doc("[router.embeddings]\nmodel = \"x\"\n", &forward(home)),
            None
        );
        assert_eq!(rewrite_doc("[[[", &forward(home)), None);
    }

    /// The brief's test: after the folder moves, the embedder resolves
    /// its model folder from the rewritten config - and did not before.
    #[cfg(feature = "bundled-embeddings")]
    #[test]
    fn the_embedder_resolves_its_model_folder_after_a_move() {
        let r = root("embedder");
        let old = r.join(".kludge");
        fake_model(&old.join("models"));
        let text = format!(
            "[router.embeddings]\nbackend = \"bundled\"\nmodel = \"bge-small-en-v1.5\"\n\n\
             [router.embeddings.bundled]\nmodel_dir = \"{}\"\n",
            old.join("models").display()
        );
        let state = |text: &str| {
            let (cfg, _) = kludge_config::Config::from_toml_str(text).unwrap();
            let dir = cfg.router.embeddings.bundled.resolved_model_dir();
            let client = kludge_agents::embeddings::EmbeddingClient::new(cfg.router.embeddings);
            (dir, client.state_text())
        };
        assert_eq!(state(&text).1, "unloaded", "it loads before the move");

        // The move: one rename, models/ with it.
        let new = r.join(".klugutils/data/kludge");
        std::fs::create_dir_all(new.parent().unwrap()).unwrap();
        std::fs::rename(&old, &new).unwrap();
        let (_, before) = state(&text);
        assert!(
            before.starts_with("disabled: bundled embedder init: missing"),
            "the old path no longer resolves: {before}"
        );

        let (moved, notes) = rewrite_doc(&text, &forward(&r)).unwrap();
        assert_eq!(notes.len(), 1, "{notes:?}");
        let (dir, after) = state(&moved);
        assert_eq!(dir, new.join("models"));
        assert_eq!(after, "unloaded", "the embedder finds model.onnx again");
        assert!(dir.join("bge-small-en-v1.5/model.onnx").is_file());
        let _ = std::fs::remove_dir_all(&r);
    }

    /// Through the store: `config` and a profile overlay are rewritten
    /// (the old text kept in the history), another document is not; a
    /// second open does nothing; moving back restores the text.
    #[test]
    fn move_paths_saves_config_and_overlays_once_and_undoes_itself() {
        let (kv, dir) = crate::config_hub::tests::temp_store("data-move");
        let store = ConfigStore::new(kv.clone());
        let home = Path::new("/nonexistent/home/u");
        let cfg = "[router.embeddings.bundled]\nmodel_dir = \"~/.kludge/models\"\n";
        let work = "[router.local]\npath = \"~/.kludge/models/llm/w/model.gguf\"\n";
        let keymaps = "# ~/.kludge/models is not a path key here\n";
        store.save(doc::CONFIG, cfg).unwrap();
        store.save("profile:work", work).unwrap();
        store.save(doc::KEYMAPS, keymaps).unwrap();

        let lines = move_paths(&store, &forward(home));
        assert_eq!(
            lines,
            vec![
                "config: config: moved with the data dir: router.embeddings.bundled.model_dir: ~/.kludge/models -> ~/.klugutils/data/kludge/models".to_string(),
                "config: profile:work: moved with the data dir: router.local.path: ~/.kludge/models/llm/w/model.gguf -> ~/.klugutils/data/kludge/models/llm/w/model.gguf".to_string(),
            ]
        );
        assert_eq!(
            store.load(doc::CONFIG).unwrap().unwrap(),
            "[router.embeddings.bundled]\nmodel_dir = \"~/.klugutils/data/kludge/models\"\n"
        );
        assert_eq!(store.load(doc::KEYMAPS).unwrap().unwrap(), keymaps);
        assert!(
            store
                .history(doc::CONFIG)
                .unwrap()
                .iter()
                .any(|h| h.text == cfg),
            "the old text is in the history"
        );
        assert!(move_paths(&store, &forward(home)).is_empty(), "once");

        assert_eq!(move_paths(&store, &back(home)).len(), 2);
        assert_eq!(store.load(doc::CONFIG).unwrap().unwrap(), cfg);
        assert_eq!(store.load("profile:work").unwrap().unwrap(), work);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Which folder a store is in, from the environment: the new one
    /// (`$KLUG_HOME` or `~/.klugutils`) or the old one; neither for a
    /// scratch dir.
    #[test]
    fn folders_follow_where_the_store_is() {
        let r = root("folders");
        let home = r.join("h");
        std::fs::create_dir_all(home.join(".kludge")).unwrap();
        std::fs::create_dir_all(home.join(".klugutils/data/kludge")).unwrap();
        std::fs::create_dir_all(r.join("scratch")).unwrap();
        let env = klug_paths::MapEnv::new().with_var("HOME", &home);
        assert_eq!(
            Folders::for_store_in(&env, &home.join(".klugutils/data/kludge")),
            Some(forward(&home))
        );
        assert_eq!(
            Folders::for_store_in(&env, &home.join(".kludge")),
            Some(back(&home))
        );
        assert_eq!(Folders::for_store_in(&env, &r.join("scratch")), None);
        let kh = r.join("kh");
        std::fs::create_dir_all(kh.join("data/kludge")).unwrap();
        let env = env.with_var("KLUG_HOME", &kh);
        let f = Folders::for_store_in(&env, &kh.join("data/kludge")).unwrap();
        assert_eq!(f.here, kh.join("data/kludge"));
        assert_eq!(f.other, home.join(".kludge"));
        let _ = std::fs::remove_dir_all(&r);
    }
}
