//! The K1 timing probe (ignored): a generated ~50k-line repo (60%
//! Python, 30% TypeScript, 10% Rust / Jenkinsfile / shell), indexed
//! with the free [`crate::HashEmbedder`] so the numbers are the index's
//! own cost. Run with
//! `cargo test -p kludge-kg --release -- --ignored probe_ --nocapture`.

use std::fmt::Write as _;
use std::path::Path;
use std::time::Instant;

use crate::chunk::{chunk_file, chunk_lines};
use crate::index::test_support::{index, tmp};
use crate::symbols::{lang_of, scan};

const NOUNS: &[&str] = &[
    "user", "account", "order", "invoice", "payment", "session", "token", "report", "ledger",
    "shipment", "profile", "catalog", "basket", "coupon", "refund", "audit",
];

fn noun(i: usize) -> &'static str {
    NOUNS[i % NOUNS.len()]
}

fn camel(s: &str) -> String {
    let mut c = s.chars();
    c.next()
        .map(|f| f.to_ascii_uppercase().to_string() + c.as_str())
        .unwrap_or_default()
}

fn python_file(i: usize, files: usize) -> String {
    let n = noun(i);
    let other = (i + 7) % files;
    let mut s = format!(
        "import os\nimport json\nfrom typing import Optional\n\nfrom svc_{other} import load_{on}_{other}\n\nMAX_{up}_{i} = 100\n\n\n",
        on = noun(other),
        up = n.to_uppercase()
    );
    for c in 0..2 {
        let _ = writeln!(s, "class {}Repo{i}x{c}:", camel(n));
        let _ = writeln!(s, "    \"\"\"Stores {n} rows for shard {i}.\"\"\"\n");
        let _ = writeln!(s, "    def __init__(self, db):\n        self.db = db\n");
        for m in 0..8 {
            let _ = writeln!(
                s,
                "    def {n}_op_{i}_{c}_{m}(self, key: str) -> Optional[dict]:"
            );
            let _ = writeln!(s, "        \"\"\"Operation {m} on a {n}.\"\"\"");
            for k in 0..9 {
                let _ = writeln!(
                    s,
                    "        value_{k} = self.db.get(key + '{k}')  # step {k}"
                );
            }
            let _ = writeln!(s, "        return load_{}_{other}(value_0)\n", noun(other));
        }
    }
    for f in 0..6 {
        let _ = writeln!(s, "\ndef helper_{i}_{f}(payload):");
        for k in 0..7 {
            let _ = writeln!(s, "    payload = json.loads(json.dumps(payload))  # {k}");
        }
        let _ = writeln!(
            s,
            "    return {}Repo{i}x0(None).{n}_op_{i}_0_{f}(payload)",
            camel(n)
        );
    }
    let _ = writeln!(
        s,
        "\n\ndef load_{n}_{i}(key):\n    return helper_{i}_0(key)\n"
    );
    s
}

fn ts_file(i: usize, files: usize) -> String {
    let n = noun(i + 3);
    let other = (i + 5) % files;
    let mut s = format!(
        "import {{ fetch{o}{other} }} from \"./mod{other}\";\nimport {{ db }} from \"./db\";\n\nexport const LIMIT_{i} = 50;\n\n",
        o = camel(noun(other + 3))
    );
    let _ = writeln!(s, "/** Fetches a {n}. */");
    let _ = writeln!(
        s,
        "export async function fetch{}{i}(id: string): Promise<unknown> {{",
        camel(n)
    );
    for k in 0..10 {
        let _ = writeln!(s, "  const v{k} = await db.get(`{n}/${{id}}/{k}`);");
    }
    let _ = writeln!(
        s,
        "  return fetch{}{other}(id);\n}}\n",
        camel(noun(other + 3))
    );
    let _ = writeln!(s, "export class {}Store{i} {{", camel(n));
    let _ = writeln!(s, "  private cache = new Map<string, unknown>();\n");
    for m in 0..10 {
        let _ = writeln!(
            s,
            "  async {n}Step{i}x{m}(key: string): Promise<unknown> {{"
        );
        for k in 0..9 {
            let _ = writeln!(
                s,
                "    if (this.cache.has(key + \"{k}\")) {{ return this.cache.get(key); }}"
            );
        }
        let _ = writeln!(s, "    return fetch{}{i}(key);\n  }}\n", camel(n));
    }
    let _ = writeln!(
        s,
        "  static create(): {}Store{i} {{\n    return new {}Store{i}();\n  }}\n}}\n",
        camel(n),
        camel(n)
    );
    let _ = writeln!(
        s,
        "export const format{}{i} = (x: unknown): string => {{\n  return JSON.stringify(x);\n}};",
        camel(n)
    );
    s
}

fn rust_file(i: usize) -> String {
    let n = noun(i + 1);
    let mut s = format!(
        "use std::collections::HashMap;\n\n/// A {n}.\npub struct {}{i} {{\n    pub id: u64,\n    pub tags: HashMap<String, String>,\n}}\n\n",
        camel(n)
    );
    let _ = writeln!(s, "impl {}{i} {{", camel(n));
    for m in 0..8 {
        let _ = writeln!(
            s,
            "    pub fn {n}_step_{i}_{m}(&self, k: &str) -> Option<&String> {{"
        );
        for q in 0..10 {
            let _ = writeln!(s, "        let _v{q} = self.tags.get(k);");
        }
        let _ = writeln!(s, "        self.tags.get(k)\n    }}\n");
    }
    s.push_str("}\n");
    s
}

fn jenkinsfile(i: usize) -> String {
    let mut s = format!(
        "def notify{i}(String msg) {{\n    echo msg\n}}\n\npipeline {{\n    agent any\n    stages {{\n"
    );
    for st in 0..6 {
        let _ = writeln!(
            s,
            "        stage('Build {i} {st}') {{\n            steps {{"
        );
        for k in 0..8 {
            let _ = writeln!(s, "                sh 'make target{k}'");
        }
        let _ = writeln!(s, "            }}\n        }}");
    }
    s.push_str("    }\n}\n");
    s
}

fn shell_file(i: usize) -> String {
    let mut s = String::from("#!/bin/sh\nset -e\n\n");
    for f in 0..6 {
        let _ = writeln!(s, "# Step {f}.\ndeploy_{i}_{f}() {{");
        for k in 0..8 {
            let _ = writeln!(s, "    echo \"step {k}\"");
        }
        s.push_str("}\n\n");
    }
    s
}

/// `(relative path, text)` for ~50k lines.
fn generate() -> Vec<(String, String)> {
    let mut out = Vec::new();
    let py_files = 100;
    for i in 0..py_files {
        out.push((format!("py/svc_{i}.py"), python_file(i, py_files)));
    }
    let ts_files = 105;
    for i in 0..ts_files {
        out.push((format!("web/mod{i}.ts"), ts_file(i, ts_files)));
    }
    for i in 0..20 {
        out.push((format!("rs/m{i}.rs"), rust_file(i)));
    }
    for i in 0..10 {
        out.push((format!("ci/{i}/Jenkinsfile"), jenkinsfile(i)));
    }
    for i in 0..15 {
        out.push((format!("scripts/d{i}.sh"), shell_file(i)));
    }
    out
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    v[v.len() / 2]
}

#[test]
#[ignore]
fn probe_index_and_search_50k_lines() {
    let files = generate();
    let lines: usize = files.iter().map(|(_, t)| t.lines().count()).sum();
    let by_lang = |ext: &str| -> usize {
        files
            .iter()
            .filter(|(p, _)| p.ends_with(ext))
            .map(|(_, t)| t.lines().count())
            .sum()
    };
    println!(
        "repo: {} files, {lines} lines (py {}, ts {}, rs {}, Jenkinsfile {}, sh {})",
        files.len(),
        by_lang(".py"),
        by_lang(".ts"),
        by_lang(".rs"),
        by_lang("Jenkinsfile"),
        by_lang(".sh")
    );

    let cfg = kludge_config::CoderIndexConfig::default();
    let t = Instant::now();
    let mut symbols = Vec::new();
    for (p, text) in &files {
        let lang = lang_of(Path::new(p)).expect("generated languages");
        symbols.push(scan("/r", p, text, lang));
    }
    let scan_ms = t.elapsed().as_secs_f64() * 1e3;
    let nsym: usize = symbols.iter().map(Vec::len).sum();
    let old: usize = files
        .iter()
        .map(|(_, t)| chunk_lines(t, cfg.chunk_lines, cfg.chunk_overlap).len())
        .sum();
    let t = Instant::now();
    let new: usize = files
        .iter()
        .zip(&symbols)
        .map(|((_, t), s)| chunk_file(t, s, &cfg).len())
        .sum();
    let chunk_ms = t.elapsed().as_secs_f64() * 1e3;
    // `KG_PROBE_DUMP=<dir>`: the embedded texts of a sample (12 Python,
    // 6 TypeScript, 2 Rust files) cut both ways, one JSON string per
    // line, for timing a real embedder on them.
    if let Some(dir) = std::env::var_os("KG_PROBE_DUMP") {
        let dir = std::path::PathBuf::from(dir);
        std::fs::create_dir_all(&dir).unwrap();
        let sample: Vec<usize> = (0..12).chain(100..106).chain(205..207).collect();
        let (mut o, mut n) = (String::new(), String::new());
        for &i in &sample {
            let (p, text) = &files[i];
            for (a, b, c) in chunk_lines(text, cfg.chunk_lines, cfg.chunk_overlap) {
                let e = format!("repo/{p} | lines {a}-{b}\n{c}");
                o.push_str(&serde_json::to_string(&e).unwrap());
                o.push('\n');
            }
            for c in chunk_file(text, &symbols[i], &cfg) {
                n.push_str(
                    &serde_json::to_string(&crate::chunk::embed_text("repo", p, &c)).unwrap(),
                );
                n.push('\n');
            }
        }
        std::fs::write(dir.join("old.jsonl"), o).unwrap();
        std::fs::write(dir.join("new.jsonl"), n).unwrap();
    }
    println!("scan: {scan_ms:.1} ms, {nsym} symbols");
    println!(
        "chunks: old (chunk_lines) {old}, new (chunk_file) {new}; chunk_file {chunk_ms:.1} ms"
    );

    let root = tmp("probe-repo");
    for (p, text) in &files {
        let f = root.join(p);
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, text).unwrap();
    }
    let (ix, db) = index();
    let t = Instant::now();
    let stats = ix.index_repo(&root).unwrap();
    let index_ms = t.elapsed().as_secs_f64() * 1e3;
    println!(
        "index: {index_ms:.0} ms ({} files, {} chunks, {} symbols, {} uses edges)",
        stats.files_indexed, stats.chunks_added, stats.symbols, stats.edges
    );
    let t = Instant::now();
    let again = ix.index_repo(&root).unwrap();
    println!(
        "re-index, nothing changed: {:.0} ms ({} files cut)",
        t.elapsed().as_secs_f64() * 1e3,
        again.files_indexed
    );
    // An incremental run with one new symbol: `Optional` is imported and
    // named by every Python file and defined nowhere until now.
    std::fs::write(
        root.join("py/typing_shim.py"),
        "class Optional:\n    \"\"\"A stand-in.\"\"\"\n    pass\n",
    )
    .unwrap();
    let t = Instant::now();
    let inc = ix.index_repo(&root).unwrap();
    let svc0 = crate::edges::SymbolId::file(&inc_root(&root), "py/svc_0.py");
    let into_new = ix
        .edges_out(&svc0, crate::edges::USES)
        .iter()
        .any(|e| e.dst.qualname == "Optional");
    println!(
        "incremental, one new symbol 100 unchanged files name: {:.0} ms ({} file cut, {} edges written; svc_0.py -> Optional: {into_new})",
        t.elapsed().as_secs_f64() * 1e3,
        inc.files_indexed,
        inc.edges
    );
    // One new symbol nothing names.
    std::fs::write(
        root.join("py/lonely.py"),
        "def lonely_function_xyz():\n    pass\n",
    )
    .unwrap();
    let t = Instant::now();
    let inc = ix.index_repo(&root).unwrap();
    println!(
        "incremental, one new symbol nothing names: {:.0} ms ({} file cut, {} edges written)",
        t.elapsed().as_secs_f64() * 1e3,
        inc.files_indexed,
        inc.edges
    );
    k2_probe(&ix, &root, &stats, &again);
    recovery_probe(&ix, &root);

    let queries: Vec<String> = (0..20)
        .map(|i| match i % 4 {
            0 => format!("where is load_{}_{i} defined", noun(i)),
            1 => format!("{}Store{i} cache lookup", camel(noun(i + 3))),
            2 => "parse the payload json and return the repo operation".to_string(),
            _ => format!("deploy step {i} make target"),
        })
        .collect();
    let k = 8;
    // Warm the readers once.
    let _ = ix.search(&queries[0], k).unwrap();
    let mut hybrid = Vec::new();
    let mut vector = Vec::new();
    let mut named_first = 0;
    for q in &queries {
        let t = Instant::now();
        let hits = ix.search(q, k).unwrap();
        hybrid.push(t.elapsed().as_secs_f64() * 1e3);
        if q.starts_with("where is load_")
            && hits
                .first()
                .and_then(|h| h.symbol.as_deref())
                .is_some_and(|s| q.contains(s))
        {
            named_first += 1;
        }
        let t = Instant::now();
        let qv = ix.embedder().embed(q).unwrap();
        let _ = ix.vector_candidates(&qv, k, k * 4, &|_| true).unwrap();
        vector.push(t.elapsed().as_secs_f64() * 1e3);
    }
    println!(
        "search x{} (k={k}): hybrid median {:.2} ms max {:.2} ms | vector-only median {:.2} ms max {:.2} ms",
        queries.len(),
        median(hybrid.clone()),
        hybrid.iter().cloned().fold(0.0, f64::max),
        median(vector.clone()),
        vector.iter().cloned().fold(0.0, f64::max)
    );
    println!("named-symbol queries with that symbol first: {named_first}/5");
    println!("store: {} KiB", db.size_on_disk() / 1024);
    let _ = std::fs::remove_dir_all(root);
}

/// The canonical root string a run stores.
fn inc_root(root: &Path) -> String {
    crate::index::canonical_root(root).display().to_string()
}

/// K2's own numbers: the hub's cost and the upgrade pass over the
/// fixture (a 5.0 store: versions "5", no hub facts in the file metas).
fn k2_probe(
    ix: &crate::index::Index,
    root: &Path,
    first: &crate::index::IndexStats,
    again: &crate::index::IndexStats,
) {
    println!(
        "hub: {} us in the first run, {} us in a no-change run",
        first.hub_us, again.hub_us
    );
    ix.downgrade_to_v5_for_probe(root);
    let stale = ix.stale_roots();
    let t = Instant::now();
    let runs = ix.index_all(&stale, &|_, _| {});
    let s = runs[0].1.as_ref().unwrap();
    println!(
        "upgrade pass 5 -> {} over the fixture: {:.0} ms ({} root, {} files cut, {} us hub); stale after: {}",
        crate::index::INDEX_VERSION,
        t.elapsed().as_secs_f64() * 1e3,
        stale.len(),
        s.files_indexed,
        s.hub_us,
        ix.stale_roots().len()
    );
}

/// 8.2's numbers: the conversion run (a 7.x root: nothing re-cut, the
/// orphan sweep), the redo of a run cut short (the sweep and every
/// file's edge pass), and a plain no-change run beside them (one marker
/// write and delete more than before).
fn recovery_probe(ix: &crate::index::Index, root: &Path) {
    let t = Instant::now();
    ix.index_repo(root).unwrap();
    let plain = t.elapsed().as_secs_f64() * 1e3;
    ix.set_root_version_for_probe(root, "7");
    let t = Instant::now();
    let conv = ix.index_repo(root).unwrap();
    let conv_ms = t.elapsed().as_secs_f64() * 1e3;
    ix.mark_cut_short_for_probe(root);
    let t = Instant::now();
    let redo = ix.index_repo(root).unwrap();
    let redo_ms = t.elapsed().as_secs_f64() * 1e3;
    let t = Instant::now();
    let audit = ix.audit_root(root).unwrap();
    let audit_ms = t.elapsed().as_secs_f64() * 1e3;
    println!(
        "no-change run {plain:.1} ms | conversion 7 -> {} (sweep {} chunks): {conv_ms:.1} ms ({} cut) | redo after a cut-short run: {redo_ms:.1} ms ({} edges) | audit {audit_ms:.1} ms, consistent: {}",
        crate::index::INDEX_VERSION,
        audit.stored_chunks,
        conv.files_indexed,
        redo.edges,
        audit.is_consistent()
    );
}

/// K3: the neighbourhood (build + pack) over the same fixture, with 200
/// notes (every tenth a decision, 20 linked to a symbol through
/// `notes/code_links`), 20 queries; the plain hybrid search beside it.
#[test]
#[ignore]
fn probe_neighbourhood() {
    use kludge_storage::{KvStore, NOTES_TABLE, VectorRow, VectorStore};

    use crate::neighbourhood::NeighbourhoodOpts;

    let files = generate();
    let root = tmp("probe-nb-repo");
    for (p, text) in &files {
        let f = root.join(p);
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, text).unwrap();
    }
    let (ix, db) = index();
    ix.index_repo(&root).unwrap();
    let repo_name = crate::index::canonical_root(&root)
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let mut rows = Vec::new();
    let mut links = Vec::new();
    for i in 0..200 {
        let n = noun(i);
        let decision = i % 10 == 0;
        let title = if decision {
            format!("Decision: {n} shard {i} goes through load_{n}_{i}")
        } else {
            format!("Notes on the {n} service {i}")
        };
        let body = format!(
            "## Context\nThe {n} rows of shard {i}.\n\n## Decision\nload_{n}_{i} reads through the cache; a miss asks the db.\n\n## Links\n[[{repo_name}:py/svc_{i}.py#load_{n}_{i}]]\n"
        );
        rows.push(VectorRow {
            id: format!("note{i}"),
            embedding: ix.embedder().embed(&format!("{title}\n{body}")).unwrap(),
            payload: serde_json::json!({
                "title": title, "body_md": body, "tags": if decision { vec!["decision"] } else { vec![] },
                "pinned": false, "attachments": [], "created_at": 1, "updated_at": 1,
            }),
        });
        if decision || i < 10 {
            links.push((
                crate::code_links::key(
                    &repo_name,
                    &format!("py/svc_{i}.py"),
                    &format!("load_{n}_{i}"),
                ),
                crate::code_links::encode_refs(&[crate::code_links::LinkRef {
                    id: format!("note{i}"),
                    title,
                    line: 8,
                }]),
            ));
        }
    }
    VectorStore::upsert(db.as_ref(), NOTES_TABLE, &rows).unwrap();
    links.push((crate::code_links::GEN_KEY.to_vec(), b"1".to_vec()));
    KvStore::put_many(db.as_ref(), crate::code_links::TABLE, &links).unwrap();

    let queries: Vec<String> = (0..20)
        .map(|i| match i % 4 {
            0 => format!("where is load_{}_{i} defined", noun(i)),
            1 => format!("{}Store{i} cache lookup", camel(noun(i + 3))),
            2 => "parse the payload json and return the repo operation".to_string(),
            _ => format!("deploy step {i} make target"),
        })
        .collect();
    let opts = NeighbourhoodOpts::default();
    let _ = ix.neighbourhood(&queries[0], &opts).unwrap();
    let _ = ix.search(&queries[0], opts.top_k).unwrap();
    let (mut build, mut pack, mut search) = (Vec::new(), Vec::new(), Vec::new());
    let (mut t2k, mut t4k) = (Vec::new(), Vec::new());
    let (mut syms, mut uses, mut notes, mut linked) = (0, 0, 0, 0);
    for q in &queries {
        let t = Instant::now();
        let _ = ix.search(q, opts.top_k).unwrap();
        search.push(t.elapsed().as_secs_f64() * 1e3);
        let t = Instant::now();
        let n = ix.neighbourhood(q, &opts).unwrap();
        build.push(t.elapsed().as_secs_f64() * 1e3);
        let t = Instant::now();
        let a = n.pack(2000);
        let b = n.pack(4000);
        pack.push(t.elapsed().as_secs_f64() * 1e3 / 2.0);
        t2k.push(a.tokens as f64);
        t4k.push(b.tokens as f64);
        syms += n.symbols.len();
        uses += n.uses.len();
        notes += n.notes.len();
        linked += n.linked.len();
    }
    let q = queries.len();
    println!(
        "neighbourhood x{q} (top_k {}, uses_cap {}, note_k {}): build median {:.2} ms max {:.2} ms | pack median {:.3} ms | plain search median {:.2} ms",
        opts.top_k,
        opts.uses_cap,
        opts.note_k,
        median(build.clone()),
        build.iter().cloned().fold(0.0, f64::max),
        median(pack),
        median(search)
    );
    println!(
        "tokens: pack(2000) median {:.0} max {:.0} | pack(4000) median {:.0} max {:.0}",
        median(t2k.clone()),
        t2k.iter().cloned().fold(0.0, f64::max),
        median(t4k.clone()),
        t4k.iter().cloned().fold(0.0, f64::max)
    );
    println!(
        "per query (mean): {:.1} symbols, {:.1} uses edges, {:.1} notes, {:.1} linked",
        syms as f64 / q as f64,
        uses as f64 / q as f64,
        notes as f64 / q as f64,
        linked as f64 / q as f64
    );
    let _ = std::fs::remove_dir_all(root);
}
