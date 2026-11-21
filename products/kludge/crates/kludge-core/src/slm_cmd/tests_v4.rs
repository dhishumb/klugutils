//! v4 (docs/plans/local-model-v4.md, pass 1): the chat set's new flags,
//! the automatic help score on the shipped items, the PR set and its eval.
//! Fixture repos and a fixture tool only; no network, no model, nothing
//! under `~/.kludge`.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::dataset_chat::{
    self, Excerpts, NOT_COVERED, Opts, Questions, build_with, finish, messages_with,
};
use super::dataset_pr::{self, Catch, Origin, Range};
use super::score::{Label, score_help};
use super::sets::{self, ChatItem, ToolsCorpus};
use super::tests::{Repo, env_over, s, temp};
use super::{Io, run_verb};

const ME: &str = "me@example.invalid";

fn emb() -> Arc<dyn kludge_kg::Embedder> {
    Arc::new(kludge_kg::HashEmbedder)
}

fn item(id: &str, kind: &str, q: &str, a: &str, source: Option<&str>) -> ChatItem {
    ChatItem {
        id: id.into(),
        kind: kind.into(),
        q: q.into(),
        a: a.into(),
        source: source.map(str::to_string),
        required: None,
    }
}

fn io_pair() -> (std::io::Cursor<Vec<u8>>, Vec<u8>) {
    (std::io::Cursor::new(Vec::new()), Vec::new())
}

// ------------------------------------------------------------ the chat set

/// The v4 chat set over the fixture tool `ply`: the tool's train items
/// join (another tool's are skipped and counted), the absent train items
/// answer the refusal over their real excerpts, no answerable item refuses
/// with `--no-refuse-answerable`'s keep-miss 0, the fixed prompt names the
/// tool, every id is set, and every line that survives the automatic check
/// has its target's keys in its own excerpts.
#[test]
fn the_chat_set_adds_tools_and_absent_train_and_never_refuses_an_answerable_item() {
    let (dir, ply) = crate::help_corpus::tests::ply_tool("v4-chat-tools");
    let tools = sets::tools_corpus(std::slice::from_ref(&ply));
    let system = crate::help_corpus::compact_system_prompt_for(std::slice::from_ref(&ply));
    assert!(system.contains("ply"), "the live prompt names the tool");
    let guides = sets::parse_train_guides(sets::TRAIN_GUIDES, "g").unwrap();
    let eval = sets::all_eval_questions().unwrap();
    let tools_train = vec![
        item(
            "pt1",
            "ply",
            "how do i split a ply pane side by side",
            "`ctrl+b %` splits it side by side.",
            Some("ply:docs/USER_GUIDE.md#Panes"),
        ),
        item(
            "pt2",
            "ply",
            "what opens a new tab in ply",
            "`ctrl+b c` opens a tab.",
            Some("ply:docs/USER_GUIDE.md#Tabs"),
        ),
        item(
            "zt1",
            "zed",
            "how do i quit zed",
            "`q`.",
            Some("zed:README.md#Keys"),
        ),
    ];
    let absent_train = vec![
        item("at1", "absent", "can kludge play music files", "No.", None),
        item(
            "at2",
            "ply",
            "does ply have a built in music player",
            "No.",
            None,
        ),
    ];
    let e = emb();
    let o = Opts {
        embedder: Some(&e),
        guides: &guides,
        guides_file: "g",
        eval: &eval,
        n: 260,
        seed: 7,
        budget: 700,
        keep_miss: 0.0,
        questions: Questions::Queries,
        tools: &tools,
        tools_train: &tools_train,
        tools_file: "t",
        absent_train: &absent_train,
        absent_file: "a",
        system: system.clone(),
    };
    let mut b = build_with(&o).unwrap();
    assert_eq!(b.tools_skipped, 1, "zed is not configured");
    let ids: HashSet<&str> = b.examples.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(ids.len(), b.examples.len(), "ids are unique");
    assert!(
        ids.contains("pt1") && ids.contains("pt2") && ids.contains("at1") && ids.contains("at2")
    );
    assert!(
        b.examples.iter().any(|e| e.id.starts_with("k-"))
            && b.examples.iter().any(|e| e.id.starts_with("g-"))
    );
    for e in &b.examples {
        assert_eq!(e.system, system);
        if e.answerable() {
            assert_ne!(
                e.answer, NOT_COVERED,
                "an answerable item never refuses: {}",
                e.q
            );
            assert_ne!(e.state, Excerpts::KeptMissing);
        }
    }
    let (ix, _) = dataset_chat::dataset_index_with(Some(&e), Questions::Queries, &tools);
    for id in ["at1", "at2"] {
        let x = b.examples.iter().find(|x| x.id == id).unwrap();
        assert_eq!(x.answer, NOT_COVERED);
        let (_, plain, _) = messages_with(&ix, Some(&e), &x.q, 700, &Default::default(), &system);
        assert_eq!(x.user, plain, "the real excerpts");
    }
    let pt1 = b.examples.iter().find(|x| x.id == "pt1").unwrap();
    assert_eq!(pt1.tool.as_deref(), Some("ply"));
    assert!(pt1.user.contains("ctrl+b %"), "{}", pt1.user);
    let n = b.examples.len();
    let f = finish(&mut b.examples, &HashMap::new());
    assert_eq!(n, b.examples.len() + f.dropped.len());
    for x in &b.examples {
        let refusal = kludge_agents::local::is_refusal(&x.answer);
        assert_eq!(
            score_help(&x.answer, "", x.excerpt_text(), &x.system, refusal),
            Label::Correct,
            "{}",
            x.q
        );
        if !refusal {
            let ex = sets::loose(x.excerpt_text());
            let sys = sets::loose(&x.system);
            assert_ne!(
                kludge_agents::local::keys_grounded(&x.answer, &[&ex, &sys]),
                Some(false),
                "{}",
                x.q
            );
        }
    }
    // An absent or tools train question near an eval one is refused.
    let near = vec![item(
        "at9",
        "absent",
        &format!("{}?", eval[0].q),
        "No.",
        None,
    )];
    let err = build_with(&Opts {
        absent_train: &near,
        ..o
    })
    .map(|_| ())
    .unwrap_err();
    assert!(err.contains("a:at9") && err.contains(&eval[0].id), "{err}");
    let _ = std::fs::remove_dir_all(dir);
}

/// The tools train items are read whole before a refusal: every item whose
/// source does not resolve or whose answer names keys its source lacks is
/// named in the one error, each with every missing key; with them gone,
/// the rest read.
#[test]
fn tools_items_names_every_bad_item_at_once() {
    let (dir, ply) = crate::help_corpus::tests::ply_tool("v4-tools-bad");
    let tools = sets::tools_corpus(std::slice::from_ref(&ply));
    let (ix, _) = dataset_chat::dataset_index_with(None, Questions::Queries, &tools);
    let good = item(
        "pt1",
        "ply",
        "how do i split a ply pane side by side",
        "`ctrl+b %` splits it side by side.",
        Some("ply:docs/USER_GUIDE.md#Panes"),
    );
    let items = vec![
        item(
            "pt2",
            "ply",
            "what closes a ply window",
            "`ctrl+b &` closes it.",
            Some("ply:docs/USER_GUIDE.md#Windows"),
        ),
        good.clone(),
        item(
            "pt3",
            "ply",
            "what opens a new tab in ply",
            "`ctrl+b c` opens one, `ctrl+b n` and `ctrl+b p` walk them.",
            Some("ply:docs/USER_GUIDE.md#Tabs"),
        ),
        item(
            "pt4",
            "ply",
            "how do i install ply",
            "`make uninstall`.",
            Some("ply:README.md#Install"),
        ),
    ];
    let err = dataset_chat::tools_items(&ix, &items, &[], "t.jsonl")
        .map(|_| ())
        .unwrap_err();
    assert!(err.starts_with("3 item(s)"), "{err}");
    assert!(
        err.contains("t.jsonl:pt2: ") && err.contains("names no section of the `ply` docs"),
        "{err}"
    );
    assert!(
        err.contains("t.jsonl:pt3: the answer names `ctrl+b n`, `ctrl+b p`,"),
        "{err}"
    );
    assert!(
        !err.contains("`ctrl+b c`"),
        "a key the source has is not named: {err}"
    );
    assert!(
        err.contains("t.jsonl:pt4: the answer names `make uninstall`,"),
        "{err}"
    );
    assert!(!err.contains("pt1"), "{err}");
    assert_eq!(err.lines().count(), 4, "{err}");
    let ok = dataset_chat::tools_items(&ix, &[good], &[], "t.jsonl").unwrap();
    assert_eq!(ok.len(), 1);
    assert_eq!(ok[0].id, "pt1");
    let _ = std::fs::remove_dir_all(dir);
}

/// `--gold`: a grounded gold answer replaces the target, one naming a key
/// its excerpts lack is refused (and the line keeps its own), an unknown id
/// is counted; then the automatic check drops a line whose target names a
/// key its excerpts lack.
#[test]
fn gold_answers_are_checked_against_their_own_excerpts() {
    let guides = sets::parse_train_guides(sets::TRAIN_GUIDES, "g").unwrap();
    let e = emb();
    let tools = ToolsCorpus::default();
    let mut b = build_with(&Opts {
        embedder: Some(&e),
        guides: &guides[..20],
        guides_file: "g",
        eval: &[],
        n: 20,
        seed: 7,
        budget: 700,
        keep_miss: 0.0,
        questions: Questions::Queries,
        tools: &tools,
        tools_train: &[],
        tools_file: "",
        absent_train: &[],
        absent_file: "",
        system: crate::help_corpus::compact_system_prompt(),
    })
    .unwrap();
    // A key the first line's excerpts hold, and one no text has.
    let first = b.examples[0].clone();
    let key = sets::backticks(first.excerpt_text())
        .into_iter()
        .find(|k| k.len() > 1 && !k.contains(' '))
        .expect("a key in the excerpts");
    let second = b.examples[1].id.clone();
    let gold: HashMap<String, String> = [
        (first.id.clone(), format!("Press `{key}`.")),
        (second.clone(), "Press `zzQQ-not-a-key`.".to_string()),
        ("nope".to_string(), "x".to_string()),
    ]
    .into_iter()
    .collect();
    // A target the check must drop.
    b.examples[2].answer = "Press `qqXX-nowhere`.".into();
    let dropped_id = b.examples[2].id.clone();
    let f = finish(&mut b.examples, &gold);
    assert_eq!(f.gold_applied, 1);
    assert_eq!(
        f.gold_refused,
        vec![(second.clone(), vec!["zzQQ-not-a-key".to_string()])]
    );
    assert_eq!(f.gold_unmatched, ["nope"]);
    assert_eq!(b.examples[0].answer, format!("Press `{key}`."));
    assert!(
        f.dropped
            .iter()
            .any(|(id, l)| *id == dropped_id && *l == "invented"),
        "{:?}",
        f.dropped
    );
    assert!(b.examples.iter().all(|x| x.id != dropped_id));
    assert!(
        dataset_chat::parse_gold("{\"id\": \"a\"}", "g")
            .unwrap_err()
            .contains("g:1")
    );
}

/// The verb end to end: `--emit-prompts` writes one `{id, system, user,
/// ...}` line per built line, `--absent-train` adds its items with the
/// refusal, `--gold` fills a target; the files stay private.
#[test]
fn the_chat_verb_emits_prompts_and_takes_gold_and_absent_train() {
    use std::os::unix::fs::PermissionsExt;
    let dir = temp("v4-chat-verb");
    let rt = tokio::runtime::Runtime::new().unwrap();
    let env = env_over(&dir, rt.handle().clone(), "");
    let absent = dir.join("absent.jsonl");
    std::fs::write(
        &absent,
        sets::ABSENT_TRAIN
            .lines()
            .filter(|l| l.contains("\"absent\""))
            .take(5)
            .collect::<Vec<_>>()
            .join("\n"),
    )
    .unwrap();
    let prompts = dir.join("prompts.jsonl");
    let (mut inp, mut display) = io_pair();
    let mut io = Io {
        input: &mut inp,
        display: &mut display,
    };
    let args = |extra: &[&str]| {
        let mut v = vec![
            "dataset",
            "--set",
            "chat",
            "--n",
            "200",
            "--json",
            "--absent-train",
            absent.to_str().unwrap(),
            "--emit-prompts",
            prompts.to_str().unwrap(),
        ];
        v.extend_from_slice(extra);
        s(&v)
    };
    let out = run_verb(&env, &args(&[]), &mut io);
    assert_eq!(out.code(), 0, "{:?}", out.notes);
    let v: serde_json::Value = serde_json::from_str(&out.stdout).unwrap();
    assert_eq!(v["absent_train"], 5);
    assert_eq!(
        v["refusal_targets"].as_u64().unwrap(),
        5 + v["absent_excerpts"]["left_out"].as_u64().unwrap()
    );
    let lines: Vec<serde_json::Value> = std::fs::read_to_string(&prompts)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(
        lines.len() as u64,
        v["items"].as_u64().unwrap() + v["dropped_by_score"].as_array().unwrap().len() as u64
    );
    assert_eq!(
        std::fs::metadata(&prompts).unwrap().permissions().mode() & 0o777,
        0o600
    );
    for l in &lines {
        for k in ["id", "system", "user", "reference", "target", "kind", "q"] {
            assert!(!l[k].is_null(), "{k}: {l}");
        }
        assert!(
            l["user"]
                .as_str()
                .unwrap()
                .ends_with(l["q"].as_str().unwrap())
        );
    }
    assert!(
        lines
            .iter()
            .any(|l| l["kind"] == "absent_train" && l["target"] == "refusal")
    );
    // Gold for a key line: its answer becomes the target.
    let dropped: HashSet<&str> = v["dropped_by_score"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["id"].as_str().unwrap())
        .collect();
    let key_line = lines
        .iter()
        .find(|l| l["kind"] == "keys" && !dropped.contains(l["id"].as_str().unwrap()))
        .unwrap();
    let gold = dir.join("gold.jsonl");
    let answer = key_line["reference"]
        .as_str()
        .unwrap()
        .replace("press", "use");
    std::fs::write(
        &gold,
        serde_json::json!({"id": key_line["id"], "answer": answer}).to_string(),
    )
    .unwrap();
    let (mut inp, mut display) = io_pair();
    let mut io = Io {
        input: &mut inp,
        display: &mut display,
    };
    let out = run_verb(&env, &args(&["--gold", gold.to_str().unwrap()]), &mut io);
    assert_eq!(out.code(), 0, "{:?}", out.notes);
    let v: serde_json::Value = serde_json::from_str(&out.stdout).unwrap();
    assert_eq!(v["gold"]["applied"], 1, "{}", v["gold"]);
    let set = PathBuf::from(v["path"].as_str().unwrap());
    let written: Vec<String> = [set.join("train.jsonl"), set.join("valid.jsonl")]
        .iter()
        .flat_map(|f| {
            std::fs::read_to_string(f)
                .unwrap()
                .lines()
                .map(str::to_string)
                .collect::<Vec<_>>()
        })
        .map(|l| {
            serde_json::from_str::<serde_json::Value>(&l).unwrap()["messages"][2]["content"]
                .as_str()
                .unwrap()
                .to_string()
        })
        .collect();
    assert!(written.contains(&answer), "the gold target is written");
}

/// The new flags parse; `--no-refuse-answerable` is the default and takes
/// neither `--refuse-answerable` nor `--keep-miss`.
#[test]
fn the_v4_flags_parse() {
    let (cmd, _) = super::parse_verb(&s(&["dataset", "--set", "chat"])).unwrap();
    let super::Cmd::Dataset(d) = cmd else {
        panic!()
    };
    assert!(!d.refuse_answerable);
    let (cmd, _) =
        super::parse_verb(&s(&["dataset", "--set", "chat", "--keep-miss", "0.1"])).unwrap();
    let super::Cmd::Dataset(d) = cmd else {
        panic!()
    };
    assert!(d.refuse_answerable, "a keep-miss share is v3's rule");
    let (cmd, _) = super::parse_verb(&s(&[
        "dataset",
        "--set",
        "chat",
        "--refuse-answerable",
        "--gold",
        "g",
        "--emit-prompts",
        "p",
        "--absent-train",
        "a",
        "--tools-train",
        "t",
    ]))
    .unwrap();
    let super::Cmd::Dataset(d) = cmd else {
        panic!()
    };
    assert!(d.refuse_answerable);
    assert_eq!(
        (d.gold, d.emit_prompts, d.absent_train, d.tools_train),
        (
            Some("g".into()),
            Some("p".into()),
            Some("a".into()),
            Some("t".into())
        )
    );
    for bad in [
        &[
            "dataset",
            "--set",
            "chat",
            "--no-refuse-answerable",
            "--keep-miss",
            "0.1",
        ][..],
        &[
            "dataset",
            "--set",
            "chat",
            "--no-refuse-answerable",
            "--refuse-answerable",
        ],
        &["dataset", "--set", "pr"],
        &["eval", "--set", "prs", "--agent", "a"],
    ] {
        assert!(super::parse_verb(&s(bad)).is_err(), "{bad:?}");
    }
    let (cmd, _) = super::parse_verb(&s(&[
        "dataset",
        "--set",
        "pr",
        "--repo",
        "r",
        "--no-releases",
        "--catch-releases",
        "2",
        "--catch-commits",
        "9",
        "--ranges",
        "50",
        "--max-items",
        "12",
        "--eval-ranges",
        "e",
    ]))
    .unwrap();
    let super::Cmd::Dataset(d) = cmd else {
        panic!()
    };
    assert_eq!(
        (
            d.holdout,
            d.from_releases,
            d.catch_releases,
            d.catch_commits,
            d.ranges,
            d.max_items
        ),
        (dataset_pr::EVAL_PER_BUCKET, false, 2, 9, 50, 12)
    );
    assert_eq!(d.eval_ranges, Some("e".into()));
    let (cmd, _) = super::parse_verb(&s(&["dataset", "--set", "pr", "--repo", "r"])).unwrap();
    let super::Cmd::Dataset(d) = cmd else {
        panic!()
    };
    assert_eq!(
        (d.catch_commits, d.ranges, d.max_items),
        (40, 400, 150),
        "the defaults"
    );
    for set in ["chat", "tools", "absent", "tests", "pr", "commits"] {
        assert!(
            super::parse_verb(&s(&["eval", "--set", set, "--agent", "a", "--gold", "g"])).is_ok(),
            "{set}"
        );
    }
}

// ------------------------------------------------------ the shipped sets

/// The v4 files: 60 kludge eval items, 60 tools eval items (20 a tool), the
/// tools' train items (about 300, every one naming its tool and sourced in
/// its docs) and the absent train items (80, no source); no train question
/// near any eval one, ids unique across the files.
#[test]
fn the_v4_sets_ship_and_stay_disjoint() {
    let chat = sets::parse_chat_eval(sets::CHAT_EVAL, "chat-eval").unwrap();
    assert_eq!(chat.len(), 60);
    let tools_eval = sets::parse_tools_eval_shape(sets::TOOLS_EVAL, "tools-eval").unwrap();
    assert_eq!(tools_eval.len(), 60);
    for t in ["plyterm", "ermine", "tatami"] {
        assert_eq!(
            tools_eval.iter().filter(|i| i.kind == t).count(),
            18,
            "{t}: 10 + 8 new"
        );
    }
    let train = sets::parse_tools_eval_shape(sets::TOOLS_TRAIN, "chat-train-tools").unwrap();
    assert_eq!(train.len(), 300);
    for t in ["plyterm", "ermine", "tatami"] {
        assert_eq!(train.iter().filter(|i| i.kind == t).count(), 100, "{t}");
    }
    assert!(
        train
            .iter()
            .all(|i| i.source.is_some() && i.q.contains(&i.kind))
    );
    let absent = sets::parse_chat_items_any_tool(sets::ABSENT_TRAIN, "absent-train").unwrap();
    assert_eq!(absent.len(), 80);
    assert!(absent.iter().all(|a| a.source.is_none()));
    assert_eq!(absent.iter().filter(|a| a.kind == "absent").count(), 40);
    let eval = sets::all_eval_questions().unwrap();
    let guides = sets::parse_train_guides(sets::TRAIN_GUIDES, "g").unwrap();
    for t in train.iter().chain(&absent) {
        for e in &eval {
            assert!(
                sets::jaccard(&t.q, &e.q) < dataset_chat::NEAR_DUP,
                "{} ~ {} {}",
                t.q,
                e.id,
                e.q
            );
        }
    }
    for g in &guides {
        for e in &eval {
            assert!(
                sets::jaccard(&g.q, &e.q) < dataset_chat::NEAR_DUP,
                "{} ~ {}",
                g.q,
                e.q
            );
        }
    }
    let mut ids = HashSet::new();
    for i in eval.iter().chain(&train).chain(&absent) {
        assert!(ids.insert(i.id.clone()), "id {} twice", i.id);
    }
    // The files on disk are the binary's.
    let docs = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../docs/slm");
    for (f, text) in [
        ("tools-eval.jsonl", sets::TOOLS_EVAL),
        ("absent-eval.jsonl", sets::ABSENT_EVAL),
        ("chat-train-tools.jsonl", sets::TOOLS_TRAIN),
        ("absent-train.jsonl", sets::ABSENT_TRAIN),
    ] {
        assert_eq!(std::fs::read_to_string(docs.join(f)).unwrap(), text, "{f}");
    }
}

/// Every shipped help eval item (`chat-eval`, `tools-eval`): an
/// answerable item carries `required` keys, each a whole key of its gold
/// answer, and its gold answer scores `correct` (against its source
/// section and the fixed prompt; a tool item's section only resolves where
/// the tool is configured, so against the fixed prompt and the gold); an
/// absent item has no `required` and only the refusal scores `correct`.
#[test]
fn every_shipped_eval_items_gold_scores_correct() {
    let fixed = crate::help_corpus::compact_system_prompt();
    let tools = ToolsCorpus::default();
    let chat = sets::parse_chat_eval(sets::CHAT_EVAL, "chat-eval").unwrap();
    let tool_items = sets::parse_tools_eval_shape(sets::TOOLS_EVAL, "tools-eval").unwrap();
    assert_eq!(chat.len() + tool_items.len(), 120);
    for (c, src) in chat
        .iter()
        .map(|c| {
            (
                c,
                super::eval_chat::source_text(c.source.as_deref(), &tools),
            )
        })
        .chain(tool_items.iter().map(|c| (c, String::new())))
    {
        if c.kind == "absent" {
            assert!(
                c.required.is_none(),
                "{}: an absent item requires nothing",
                c.id
            );
            assert_eq!(
                super::score::score_help_with(NOT_COVERED, &c.a, None, &src, &fixed, true),
                Label::Correct,
                "{}",
                c.id
            );
            continue;
        }
        let req = c
            .required
            .as_deref()
            .unwrap_or_else(|| panic!("{} has no `required`", c.id));
        let gold = super::score::norm(&c.a);
        for k in req {
            assert!(
                kludge_agents::local::has_key(&gold, &super::score::norm(k)),
                "{}: `{k}` is not in the gold",
                c.id
            );
        }
        assert_eq!(
            super::score::score_help_with(&c.a, &c.a, Some(req), &src, &fixed, false),
            Label::Correct,
            "{}",
            c.id
        );
        assert_eq!(
            super::score::score_help_with(NOT_COVERED, &c.a, Some(req), &src, &fixed, false),
            Label::Refused,
            "{}",
            c.id
        );
        assert_eq!(
            super::score::score_help_with(
                "Press `qqZZ-nowhere`.",
                &c.a,
                Some(req),
                &src,
                &fixed,
                false
            ),
            Label::Invented,
            "{}",
            c.id
        );
        // An answer that names only the required keys is enough.
        let only: Vec<String> = req.iter().map(|k| format!("`{k}`")).collect();
        let only = format!("Use {}.", only.join(" then "));
        assert_eq!(
            super::score::score_help_with(&only, &c.a, Some(req), &src, &fixed, false),
            Label::Correct,
            "{}: {only}",
            c.id
        );
    }
    // A required key missing from the gold, or one on an absent item, is
    // refused when the set is read.
    let bad = r#"{"id": "z1", "kind": "kludge", "q": "q?", "a": "Press `zM`.", "source": "ref:Global keys > Global", "required": ["zR"]}"#;
    assert!(
        sets::parse_chat_eval(bad, "x")
            .unwrap_err()
            .contains("required `zR` is not in the gold")
    );
    let bad =
        r#"{"id": "z1", "kind": "absent", "q": "q?", "a": "No.", "source": null, "required": []}"#;
    assert!(
        sets::parse_chat_eval(bad, "x")
            .unwrap_err()
            .contains("absent item")
    );
}

/// `docs/slm/tools-eval.jsonl` against the tools a config names, as `slm
/// eval --set tools` reads it: `KLUDGE_SLM_TOOLS_CONFIG` is a config file
/// with the `[[chat.help_docs]]` tables (`~/.kludge/slm/tools/eval-agents-
/// v4.toml`); unset, the test is skipped (the tools are cloned only on the
/// owner's machine). Every file the tables list is read, every item's
/// source resolves in those docs, every key a gold answer names is a whole
/// key of its source section, and the gold scores as
/// [`every_shipped_eval_items_gold_scores_correct`] scores it - with the
/// section's text and the fixed prompt that names the tools.
#[test]
fn the_tools_eval_resolves_against_the_configured_docs() {
    let Some(path) = std::env::var_os("KLUDGE_SLM_TOOLS_CONFIG") else {
        eprintln!("KLUDGE_SLM_TOOLS_CONFIG unset: the tools eval check skipped");
        return;
    };
    let text = std::fs::read_to_string(&path).unwrap();
    let (config, _) = kludge_config::Config::from_toml_str(&text).unwrap();
    let docs = &config.chat.help_docs;
    assert!(!docs.is_empty(), "no [[chat.help_docs]] in {path:?}");
    let tools = sets::tools_corpus(docs);
    assert!(tools.problems.is_empty(), "{:?}", tools.problems);
    let items = sets::parse_chat_eval_in(sets::TOOLS_EVAL, "tools-eval.jsonl", &tools).unwrap();
    let fixed = crate::help_corpus::compact_system_prompt_for(docs);
    let mut checked = 0;
    for c in items.iter().filter(|c| c.kind != "absent") {
        let src = super::eval_chat::source_text(c.source.as_deref(), &tools);
        assert!(!src.is_empty(), "{}: no source text", c.id);
        let loose = sets::loose(&src);
        for k in sets::backticks(&c.a) {
            assert!(
                kludge_agents::local::has_key(&loose, &sets::loose(&k)),
                "{}: `{k}` is not in {}",
                c.id,
                c.source.as_deref().unwrap_or("")
            );
        }
        let req = c
            .required
            .as_deref()
            .unwrap_or_else(|| panic!("{} has no `required`", c.id));
        let score =
            |a: &str| super::score::score_help_with(a, &c.a, Some(req), &src, &fixed, false);
        assert_eq!(score(&c.a), Label::Correct, "{}", c.id);
        assert_eq!(score(NOT_COVERED), Label::Refused, "{}", c.id);
        assert_eq!(score("Press `qqZZ-nowhere`."), Label::Invented, "{}", c.id);
        let only: Vec<String> = req.iter().map(|k| format!("`{k}`")).collect();
        let only = format!("Use {}.", only.join(" then "));
        assert_eq!(score(&only), Label::Correct, "{}: {only}", c.id);
        checked += 1;
    }
    eprintln!(
        "tools eval: {checked} answerable items checked against {} tool(s)",
        tools.names.len()
    );
    assert!(checked > 0);
}

/// `slm eval --rescore`: a saved chat eval file scored again. An old row
/// (no `required`, no `excerpts.texts`) takes the shipped item's
/// `required` by id and its excerpts rebuilt from the recorded sections,
/// each said in a note; a new row grounds the answer's compound keys in
/// its recorded excerpt texts (`invented` before, `wrong_key` now); an
/// absent row's refusal stays correct. Through the CLI: the table, the
/// JSON, and `--rescore` alone.
#[test]
fn rescore_scores_a_saved_eval_file_again() {
    let chat = sets::parse_chat_eval(sets::CHAT_EVAL, "c").unwrap();
    let c01 = chat.iter().find(|c| c.id == "c01").unwrap();
    let answer =
        "`zz / zt / zb` scroll the cursor line, and `/  n  N  *  #  :N` lands inside a closed one.";
    let saved = serde_json::json!({
        "set": "chat",
        "agents": ["a"],
        "items": [
            {"id": "c01", "kind": "kludge", "question": c01.q, "reference": c01.a, "source": c01.source,
             "drafts": {"a": {"text": c01.a, "label": "correct"}},
             "excerpts": {"chunks": [c01.source, c01.source], "tokens": 600}},
            {"id": "x1", "kind": "kludge", "question": "fold all?", "reference": "`zM` closes all folds.",
             // A section that holds neither compound whole (c01's, the
             // key reference's folding section, holds both).
             "source": "docs/guides/help.md#Tab jumps", "required": ["zM"],
             "drafts": {"a": {"text": answer, "label": "invented", "excerpts_sent": true}},
             "excerpts": {"chunks": [], "tokens": 50, "texts": [
                 "--- Editor tab > Editor - view ---\n| `zz` `zt` `zb` | scroll |",
                 "--- Editor tab > Editor - search ---\n| `/` `n` `N` `*` `#` `:N` | search |"]}},
            {"id": "x2", "kind": "absent", "question": "minimap?", "reference": "No minimap.", "source": null,
             "required": null, "drafts": {"a": {"text": NOT_COVERED, "label": "correct"}}},
        ],
    });
    let tools = ToolsCorpus::default();
    let fixed = crate::help_corpus::compact_system_prompt();
    let r = super::eval_chat::rescore_value(&saved, &tools, &fixed).unwrap();
    let notes = r.notes.join("\n");
    assert!(
        notes.contains(
            "1 item(s) recorded no `required`: taken from docs/slm/chat-eval.jsonl by id"
        ),
        "{notes}"
    );
    assert!(
        notes.contains("1 item(s) have no excerpts.texts: rebuilt"),
        "{notes}"
    );
    assert!(notes.contains("1 of 3 label(s) differ"), "{notes}");
    let d = |i: usize| &r.value["items"][i]["drafts"]["a"];
    assert_eq!(d(0)["label"], "correct", "the gold answers itself");
    assert_eq!(d(1)["label"], "wrong_key");
    assert_eq!(d(1)["was"], "invented");
    assert_eq!(d(1)["ungrounded"], serde_json::json!([]));
    assert_eq!(d(1)["missing"], serde_json::json!(["zM"]));
    assert_eq!(d(1)["keys"].as_array().unwrap().len(), 9);
    assert_eq!(d(2)["label"], "correct");
    assert!(r.table.contains("wrong_key"), "{}", r.table);
    assert_eq!(r.value["summary"]["a"]["all"]["n"], 3);
    // Without the recorded excerpt texts the same draft is invented.
    let mut bare = saved.clone();
    bare["items"][1]["excerpts"]["texts"] = serde_json::json!([]);
    let r = super::eval_chat::rescore_value(&bare, &tools, &fixed).unwrap();
    assert_eq!(r.value["items"][1]["drafts"]["a"]["label"], "invented");
    // A commits file is not a help eval.
    assert!(
        super::eval_chat::rescore_value(
            &serde_json::json!({"set": "commits", "items": []}),
            &tools,
            &fixed
        )
        .is_err()
    );
    // Through the CLI contract.
    let rt = tokio::runtime::Runtime::new().unwrap();
    let dir = temp("v4-rescore");
    let file = dir.join("eval.json");
    std::fs::write(&file, serde_json::to_string(&saved).unwrap()).unwrap();
    let env = env_over(&dir, rt.handle().clone(), "");
    let (mut inp, mut display) = io_pair();
    let mut io = Io {
        input: &mut inp,
        display: &mut display,
    };
    let f = file.to_str().unwrap();
    let out = run_verb(&env, &s(&["eval", "--rescore", f, "--json"]), &mut io);
    assert_eq!(out.code(), 0, "{:?}", out.notes);
    let v: serde_json::Value = serde_json::from_str(&out.stdout).unwrap();
    assert_eq!(v["changed"], 1);
    assert_eq!(v["path"], f);
    let out = run_verb(&env, &s(&["eval", "--rescore", f]), &mut io);
    assert!(
        out.stdout
            .contains("rescore: 1 item(s) have no excerpts.texts"),
        "{}",
        out.stdout
    );
    assert!(out.stdout.contains("correct"), "{}", out.stdout);
    let out = run_verb(
        &env,
        &s(&["eval", "--rescore", f, "--set", "chat"]),
        &mut io,
    );
    assert_eq!(out.code(), 2, "--rescore takes no other flags");
    let out = run_verb(
        &env,
        &s(&["eval", "--rescore", "/nonexistent/x.json"]),
        &mut io,
    );
    assert_eq!(out.code(), 1);
    let _ = std::fs::remove_dir_all(dir);
}

/// `score_help` on real items: the "main key only" answers to c01 - c09
/// (the gold's first key), and a few by hand. `SCORE_DUMP=1` prints the
/// table the report quotes.
#[test]
fn score_help_on_the_shipped_items() {
    let chat = sets::parse_chat_eval(sets::CHAT_EVAL, "c").unwrap();
    let fixed = crate::help_corpus::compact_system_prompt();
    let tools = ToolsCorpus::default();
    let src = |c: &ChatItem| super::eval_chat::source_text(c.source.as_deref(), &tools);
    let score = |a: &str, c: &ChatItem| {
        super::score::score_help_with(
            a,
            &c.a,
            c.required.as_deref(),
            &src(c),
            &fixed,
            c.kind == "absent",
        )
    };
    let by = |id: &str| chat.iter().find(|c| c.id == id).unwrap();
    let mut dump = Vec::new();
    for c in chat.iter().filter(|c| c.kind == "kludge") {
        let keys = sets::backticks(&c.a);
        if keys.len() >= 2 {
            let one = format!("Press `{}`.", keys[0]);
            dump.push(format!(
                "{}  {:?}  {one}  -> {}  (required {:?})",
                c.id,
                c.q,
                score(&one, c).word(),
                c.required
            ));
        }
    }
    // The main key answers c01 - c09 where it is the required one.
    for (id, answer, want) in [
        ("c01", "Press `zM`.", Label::Correct),
        ("c02", "Press `<leader> r d`.", Label::Correct),
        ("c02", "Press `Space r d`.", Label::Correct),
        ("c03", "Select the lines and press `gc`.", Label::Correct),
        ("c03", "Press `gcc`.", Label::WrongKey),
        ("c04", "Press `F5`.", Label::Correct),
        ("c05", "Press `zM`.", Label::Correct),
        ("c06", "Press `s` on the hunk.", Label::Correct),
        (
            "c08",
            "Press `Z` for the reflog, then `g` on the entry.",
            Label::Correct,
        ),
        ("c08", "Press `Z`.", Label::WrongKey),
        (
            "c09",
            "Press `P` and pick `--force-with-lease`.",
            Label::Correct,
        ),
        // A grounded wrong key beside the required one is still correct.
        ("c01", "Press `zM`, or `zR` to open them.", Label::Correct),
        ("c01", "Press `zR`.", Label::WrongKey),
        ("c01", "Press `zX`.", Label::Invented),
        ("c07", NOT_COVERED, Label::Correct),
    ] {
        assert_eq!(score(answer, by(id)), want, "{id}: {answer}");
    }
    if std::env::var_os("SCORE_DUMP").is_some() {
        for l in &dump {
            println!("{l}");
        }
    }
}

// ------------------------------------------------------------ the PR set

#[test]
fn the_pr_helpers() {
    assert_eq!(dataset_pr::tag_version("v7.1.0"), Some((7, 1, 0)));
    assert_eq!(dataset_pr::tag_version("v7.1"), None);
    assert_eq!(dataset_pr::tag_version("models-v3"), None);
    let tags: Vec<String> = ["v0.10.0", "v0.2.0", "models-v1", "v0.9.1"]
        .map(String::from)
        .to_vec();
    assert_eq!(
        dataset_pr::release_pairs(&tags),
        [
            ("v0.2.0".to_string(), "v0.9.1".to_string()),
            ("v0.9.1".into(), "v0.10.0".into())
        ]
    );
    let log = "# Changelog\n\n## [Unreleased]\n\n## [1.2.0] — 2026-11-05\n\n- Adds `x`.\n\n### Fixed\n- y\n\n## [1.1.0]\n\n- old\n";
    assert_eq!(
        dataset_pr::changelog_section(log, "1.2.0").as_deref(),
        Some("- Adds `x`.\n\n### Fixed\n- y")
    );
    assert_eq!(
        dataset_pr::changelog_section(log, "1.1.0").as_deref(),
        Some("- old")
    );
    assert_eq!(dataset_pr::changelog_section(log, "1.0.0"), None);
    // Docs, CHANGELOGs and lockfiles are not review material on their own.
    for p in [
        "CHANGELOG.md",
        "README.md",
        "docs/guides/git.md",
        "crates/x/docs/notes.txt",
        "Cargo.lock",
        "web/package-lock.json",
        "LICENSE-MIT",
        "docs/slm/chat-eval.jsonl",
    ] {
        assert!(dataset_pr::is_docs_path(p), "{p}");
    }
    for p in [
        "src/app.rs",
        "src/readme_parser.rs",
        "Cargo.toml",
        "scripts/install.sh",
    ] {
        assert!(!dataset_pr::is_docs_path(p), "{p}");
    }
    assert!(dataset_pr::docs_only(&["CHANGELOG.md", "Cargo.lock"]));
    assert!(!dataset_pr::docs_only(&["CHANGELOG.md", "src/app.rs"]));
    assert!(!dataset_pr::docs_only::<&str>(&[]));
}

/// The commit-range lengths are seeded (the same seed and salt: the same
/// windows; another: others), 1..=15 long, weighted to 1-3 commits, every
/// window inside the history; a history shorter than a length clips it.
#[test]
fn commit_range_lengths_are_seeded_and_mostly_small() {
    let r = dataset_pr::cut_ranges(500, 2000, 7, "repo");
    assert_eq!(r.len(), 2000);
    assert_eq!(r, dataset_pr::cut_ranges(500, 2000, 7, "repo"));
    assert_ne!(r, dataset_pr::cut_ranges(500, 2000, 8, "repo"));
    assert_ne!(r, dataset_pr::cut_ranges(500, 2000, 7, "other"));
    let mut by_len = [0usize; 16];
    for (a, b) in &r {
        assert!(a <= b && *b < 500, "{a}..{b}");
        let len = b - a + 1;
        assert!((1..=dataset_pr::MAX_COMMITS).contains(&len), "{len}");
        by_len[len] += 1;
    }
    let small: usize = by_len[1..=3].iter().sum();
    // 64 in 100 by the weights; 2000 draws land well inside 55..75.
    assert!((1100..=1500).contains(&small), "{by_len:?}");
    assert!(by_len[1] > by_len[2] && by_len[2] > by_len[3] && by_len[3] > by_len[8]);
    assert!(
        by_len[1..=15].iter().all(|n| *n > 0),
        "every length drawn: {by_len:?}"
    );
    // Starts spread over the history.
    assert!(r.iter().any(|(a, _)| *a < 50) && r.iter().any(|(_, b)| *b > 450));
    // A short history: every window inside it.
    for (a, b) in dataset_pr::cut_ranges(2, 50, 7, "x") {
        assert!(a <= b && b < 2);
    }
    assert!(dataset_pr::cut_ranges(0, 50, 7, "x").is_empty());
    assert!(dataset_pr::cut_ranges(10, 0, 7, "x").is_empty());
}

#[test]
fn the_pr_hunk_helpers() {
    // Hunks on the old side, with the function the header names.
    let diff = "diff --git a/src/app.rs b/src/app.rs\n--- a/src/app.rs\n+++ b/src/app.rs\n@@ -4,2 +4,2 @@ pub fn load_user(id: u32) -> u32 {\n-a\n-b\n+c\n+d\n@@ -9,0 +10 @@ impl Store\n+e\n";
    assert_eq!(
        dataset_pr::old_hunks(diff),
        [
            dataset_pr::OldHunk {
                file: "src/app.rs".into(),
                start: 4,
                len: 2,
                function: Some("load_user".into())
            },
            dataset_pr::OldHunk {
                file: "src/app.rs".into(),
                start: 9,
                len: 0,
                function: Some("Store".into())
            },
        ]
    );
    assert_eq!(
        dataset_pr::hunk_function("def parse(self, x):").as_deref(),
        Some("parse")
    );
    assert_eq!(dataset_pr::hunk_function("  some prose").as_deref(), None);
    assert!(
        dataset_pr::is_fix_subject("Fix the retry loop")
            && dataset_pr::is_fix_subject("hotfix: x")
            && !dataset_pr::is_fix_subject("add retries")
    );
    let h = "a".repeat(40);
    let por = format!("{h} 4 4 2\nauthor x\n\tline\n{h} 5 5\n\tline\n");
    assert_eq!(dataset_pr::blame_commits(&por), [h].into_iter().collect());
}

#[test]
fn a_review_catches_a_fix_by_file_and_subject_or_function() {
    let c = Catch {
        file: "src/net/client.rs".into(),
        commit: "abc".into(),
        subject: "Fix the retry backoff overflow".into(),
        function: Some("next_delay".into()),
    };
    assert!(dataset_pr::review_catches(
        "In `src/net/client.rs` the backoff can overflow.",
        &c
    ));
    assert!(dataset_pr::review_catches(
        "client.rs: next_delay doubles without a cap.",
        &c
    ));
    assert!(
        !dataset_pr::review_catches("The backoff can overflow.", &c),
        "no file"
    );
    assert!(
        !dataset_pr::review_catches("client.rs looks good.", &c),
        "no word of the fix"
    );
    assert!(
        !dataset_pr::review_catches("myclient.rs: overflow", &c),
        "a whole file name"
    );
    assert_eq!(
        dataset_pr::subject_words("Fix the retry backoff overflow"),
        ["retry", "backoff", "overflow"]
    );
}

fn range(repo: &str, head: &str, time: i64, commits: &[&str]) -> Range {
    Range {
        repo: PathBuf::from(repo),
        base: format!("{head}-base"),
        head: head.into(),
        origin: Origin::Commits { n: commits.len() },
        commits: commits.iter().map(|c| c.to_string()).collect(),
        time,
    }
}

/// The eval takes per bucket the newest ranges, round-robin across repos,
/// never two that share a commit, and no large one.
#[test]
fn eval_ranges_are_the_newest_per_bucket_and_never_overlap() {
    use kludge_tab_git::draft_prompt::SizeBucket::{Large, Mid, Small};
    let rs = vec![
        (range("/a", "a1", 10, &["x1", "x2"]), Small),
        (range("/a", "a2", 20, &["x3"]), Small),
        (range("/a", "a3", 30, &["x3", "x4"]), Small),
        (range("/a", "a4", 40, &["x5"]), Large),
        (range("/b", "b1", 5, &["y1"]), Mid),
        (range("/b", "b2", 15, &["y2"]), Small),
        (range("/b", "b3", 25, &["y3"]), Mid),
    ];
    let got: Vec<&str> = dataset_pr::choose_eval(&rs, 2)
        .iter()
        .map(|&i| rs[i].0.head.as_str())
        .collect();
    // a3 (newest small of a), b3 (newest mid of b), then a2 overlaps a3's
    // x3 so a1, and b2 is small but small is full: b1 (mid).
    assert_eq!(got, ["a3", "b3", "a1", "b1"]);
    let mut seen = HashSet::new();
    for &i in &dataset_pr::choose_eval(&rs, 2) {
        assert_ne!(rs[i].1, Large);
        for c in &rs[i].0.commits {
            assert!(seen.insert(c.clone()), "{c} in two eval ranges");
        }
    }
}

/// A fixture repo for the PR set: three releases (`v0.1.0`..`v0.3.0`, each
/// with a CHANGELOG section, v0.2.0's naming a secret), a `.env` changed
/// with a secret, a function written in v0.2.0's range and fixed in
/// v0.3.0's, enough commits after for commit ranges, and last a fix of the
/// README only (docs: no catch).
fn pr_repo(tag: &str) -> Option<Repo> {
    let mut r = Repo::new(tag)?;
    let changelog = |sections: &[(&str, &str)]| {
        let mut s = String::from("# Changelog\n\n## [Unreleased]\n\n");
        for (v, body) in sections.iter().rev() {
            s.push_str(&format!("## [{v}] — 2026-11-05\n\n{body}\n\n"));
        }
        s
    };
    r.commit(
        &[
            ("README.md", "app\n"),
            ("CHANGELOG.md", &changelog(&[("0.1.0", "- First.")])),
        ],
        "initial import of the app",
        ME,
    );
    r.commit(
        &[("src/app.rs", "pub fn hello() {}\n")],
        "add the hello function",
        ME,
    );
    r.git(&["tag", "v0.1.0"], ME)?;
    r.commit(
        &[(
            "src/app.rs",
            "pub fn hello() {}\n\npub fn load_user(id: u32) -> u32 {\n    id + 2\n}\n",
        )],
        "add load_user to the app",
        ME,
    );
    r.commit(
        &[(".env", "API_TOKEN=hunter2-secret\n")],
        "read the token from the env file",
        ME,
    );
    r.commit(
        &[("src/store.rs", "pub struct Store;\n")],
        "add the store",
        ME,
    );
    r.commit(
        &[(
            "CHANGELOG.md",
            &changelog(&[
                ("0.1.0", "- First."),
                (
                    "0.2.0",
                    "- Adds `load_user` to src/app.rs. api_key=sk-live-0123456789abcdef",
                ),
            ]),
        )],
        "release notes for 0.2.0",
        ME,
    );
    r.git(&["tag", "v0.2.0"], ME)?;
    r.commit(
        &[(
            "src/app.rs",
            "pub fn hello() {}\n\npub fn load_user(id: u32) -> u32 {\n    id + 1\n}\n",
        )],
        "fix load_user off by one",
        ME,
    );
    r.commit(
        &[("src/other.rs", "pub fn other() {}\n")],
        "add the other module",
        ME,
    );
    r.commit(
        &[(
            "CHANGELOG.md",
            &changelog(&[
                ("0.1.0", "- First."),
                ("0.2.0", "- Adds `load_user`."),
                ("0.3.0", "- Fixes `load_user`."),
            ]),
        )],
        "release notes for 0.3.0",
        ME,
    );
    r.git(&["tag", "v0.3.0"], ME)?;
    for i in 0..20 {
        r.commit(
            &[(
                format!("src/m{i}.rs").as_str(),
                format!("pub fn m{i}() {{}}\n").as_str(),
            )],
            &format!("add module number {i}"),
            ME,
        );
    }
    r.commit(&[("README.md", "the app\n")], "fix the readme wording", ME);
    Some(r)
}

/// Plan test: the PR prompts are byte-identical to what the Git tab builds
/// for the same range - `pr_draft::build_prompt` over `pr_draft::gather`
/// for the description, `pr_comment_user_prompt` over the range's diff for
/// the review - with the system prompts the tab sends; a secret file's
/// hunks are withheld; the CHANGELOG target is masked; the fix is a catch
/// of the range that wrote the line.
#[test]
fn the_pr_items_are_the_tabs_prompts_and_carry_the_catches() {
    use kludge_tab_git::draft_prompt as dp;
    let Some(r) = pr_repo("v4-pr-items") else {
        return;
    };
    let rt = tokio::runtime::Runtime::new().unwrap();
    let releases = dataset_pr::release_ranges(&r.dir).unwrap();
    assert_eq!(releases.len(), 2);
    let v2 = releases
        .iter()
        .find(|x| matches!(&x.origin, Origin::Release { tag, .. } if tag == "v0.2.0"))
        .unwrap();
    assert_eq!(v2.commits.len(), 4);
    let [desc, review] = dataset_pr::items_of(rt.handle(), v2, 400).unwrap().unwrap();
    // The tab's builders over the same range.
    let input = rt
        .block_on(dp::pr_gather(
            &r.dir,
            "main",
            "release/v0.2.0",
            Some((v2.base.as_str(), v2.head.as_str())),
        ))
        .unwrap();
    let mask = |t: &str| kludge_storage::mask_text(t).0;
    let tab_desc = dp::pr_description_prompt(&input);
    assert_eq!(desc.prompt, mask(&tab_desc), "the tab's prompt, masked");
    assert!(
        tab_desc.contains("sk-live-0123456789abcdef")
            && !desc.prompt.contains("sk-live-0123456789abcdef")
    );
    assert_eq!(
        review.prompt,
        mask(&dp::pr_comment_user_prompt(v2.number(), &input.diff).unwrap())
    );
    // A commit range with nothing to mask (the cut is seeded by the
    // repo's path, so pick one whose diff holds no secret): byte for byte.
    let ranges = dataset_pr::commit_ranges(&r.dir, 7, 12).unwrap();
    assert_eq!(ranges.len(), 12);
    let mut checked = 0;
    for x in &ranges {
        assert!(matches!(x.origin, Origin::Commits { n } if (1..=15).contains(&n)));
        let input2 = rt
            .block_on(dp::pr_gather(
                &r.dir,
                "main",
                &x.head_label(),
                Some((x.base.as_str(), x.head.as_str())),
            ))
            .unwrap();
        let tab_d = dp::pr_description_prompt(&input2);
        let tab_r = dp::pr_comment_user_prompt(x.number(), &input2.diff).unwrap();
        if kludge_storage::mask_text(&tab_d).1 || kludge_storage::mask_text(&tab_r).1 {
            continue;
        }
        let [d2, r2] = dataset_pr::items_of(rt.handle(), x, 400).unwrap().unwrap();
        assert_eq!(d2.prompt, tab_d, "byte for byte");
        assert_eq!(r2.prompt, tab_r, "byte for byte");
        assert!(
            d2.prompt
                .contains(&format!("merging `{}` into `main`", x.head_label()))
        );
        checked += 1;
    }
    assert!(checked > 0, "a range with nothing to mask");
    assert_eq!(desc.system, dp::PR_DESCRIPTION_SYSTEM_PROMPT);
    assert_eq!(review.system, dp::PR_COMMENT_SYSTEM_PROMPT);
    assert!(
        desc.prompt.contains("merging `release/v0.2.0` into `main`"),
        "{}",
        desc.prompt
    );
    for p in [&desc.prompt, &review.prompt] {
        assert!(p.contains(dp::SECRET_DIFF_WITHHELD), "{p}");
        assert!(
            !p.contains("hunter2"),
            "a secret file's hunks never reach a prompt"
        );
        assert!(p.contains("load_user"));
    }
    assert!(!desc.diff.contains("hunter2"));
    let (target, from) = desc.target.clone().unwrap();
    assert_eq!(from, "changelog");
    assert!(
        target.contains("Adds `load_user`") && !target.contains("sk-live-0123456789abcdef"),
        "{target}"
    );
    assert!(review.target.is_none(), "reviews take gold");
    assert_eq!(desc.bucket, dp::SizeBucket::Small);
    // The fix in v0.3.0's range rewrote a line v0.2.0's range wrote.
    let fixes = dataset_pr::fixes(&r.dir).unwrap();
    assert_eq!(fixes.len(), 1, "one code fix; the README's is docs");
    let times: Vec<i64> = dataset_pr::version_tags(&r.dir)
        .unwrap()
        .into_iter()
        .map(|t| t.2)
        .collect();
    let window = dataset_pr::CatchWindow {
        tag_times: &times,
        releases: 3,
        commit_times: &[],
        commits: 0,
    };
    let c = dataset_pr::find_catches(v2, &fixes, &window);
    assert_eq!(c.len(), 1, "{c:?}");
    assert_eq!(
        (c[0].file.as_str(), c[0].subject.as_str()),
        ("src/app.rs", "fix load_user off by one")
    );
    let v3 = releases
        .iter()
        .find(|x| matches!(&x.origin, Origin::Release { tag, .. } if tag == "v0.3.0"))
        .unwrap();
    assert!(
        dataset_pr::find_catches(v3, &fixes, &window).is_empty(),
        "its own fix is no catch of itself"
    );
    let _ = std::fs::remove_dir_all(&r.dir);
}

/// A one-commit range (`add load_user`) and the fix four first-parent
/// commits later (the `.env`, the store, the 0.2.0 notes, then the fix):
/// `--catch-commits 3` misses it, 4 finds it; the release half alone needs
/// two tags (v0.2.0 comes before the fix); the longer of the two windows
/// counts; both halves off finds nothing.
#[test]
fn the_catch_commits_window_is_honoured() {
    let Some(r) = pr_repo("v4-pr-catch-window") else {
        return;
    };
    let log = r.git(&["log", "--format=%H %P %s"], ME).unwrap();
    let (head, base) = log
        .lines()
        .find_map(|l| {
            let mut f = l.splitn(3, ' ');
            let (h, p, subj) = (f.next()?, f.next()?, f.next()?);
            (subj == "add load_user to the app").then(|| (h.to_string(), p.to_string()))
        })
        .unwrap();
    let line = serde_json::json!({
        "repo_path": r.dir.display().to_string(),
        "base": base,
        "head": head,
        "origin": {"type": "commits", "n": 1},
    });
    let range = dataset_pr::read_ranges(&line.to_string(), "t")
        .unwrap()
        .remove(0);
    assert_eq!(range.commits.len(), 1);
    let fixes = dataset_pr::fixes(&r.dir).unwrap();
    let tags: Vec<i64> = dataset_pr::version_tags(&r.dir)
        .unwrap()
        .into_iter()
        .map(|t| t.2)
        .collect();
    let commits = dataset_pr::commit_times(&r.dir).unwrap();
    let found = |releases: usize, n: usize| {
        let w = dataset_pr::CatchWindow {
            tag_times: &tags,
            releases,
            commit_times: &commits,
            commits: n,
        };
        dataset_pr::find_catches(&range, &fixes, &w)
            .iter()
            .map(|c| c.subject.clone())
            .collect::<Vec<_>>()
    };
    let fix = vec!["fix load_user off by one".to_string()];
    assert!(
        found(0, 3).is_empty(),
        "three commits stop short of the fix"
    );
    assert_eq!(found(0, 4), fix, "the fourth commit is the fix");
    assert!(found(1, 0).is_empty(), "v0.2.0 comes before the fix");
    assert_eq!(found(2, 0), fix, "v0.3.0 comes after it");
    assert_eq!(found(1, 4), fix, "the longer window counts");
    assert_eq!(found(1, 3), Vec::<String>::new());
    assert!(found(0, 0).is_empty(), "both halves off");
    assert_eq!(found(0, 500), fix, "fewer commits than asked: no end");
    let _ = std::fs::remove_dir_all(&r.dir);
}

/// The verb end to end: eval ranges are held out per bucket, no train
/// range shares a commit with one, the files are private, `--emit-prompts`
/// lists every item; then `eval --set pr` runs headless with an echo agent
/// and the gold `reference`: blind labels, grounding and catches per agent.
#[test]
fn the_pr_set_holds_out_its_eval_and_eval_runs_headless() {
    use std::os::unix::fs::PermissionsExt;
    let Some(r) = pr_repo("v4-pr-verb") else {
        return;
    };
    let dir = temp("v4-pr-verb-slm");
    let rt = tokio::runtime::Runtime::new().unwrap();
    let agents = "[[agents]]\nname = \"echo\"\nkind = \"echo\"\nroles = [\"pr_comment\"]\nenv = { KLUDGE_ECHO_DELAY_MS = \"0\" }\n";
    let env = env_over(&dir, rt.handle().clone(), agents);
    let prompts = dir.join("prompts.jsonl");
    let repo = r.dir.display().to_string();
    let (mut inp, mut display) = io_pair();
    let mut io = Io {
        input: &mut inp,
        display: &mut display,
    };
    let out = run_verb(
        &env,
        &s(&[
            "dataset",
            "--set",
            "pr",
            "--repo",
            &repo,
            "--holdout",
            "1",
            "--emit-prompts",
            prompts.to_str().unwrap(),
            "--json",
        ]),
        &mut io,
    );
    assert_eq!(out.code(), 0, "{:?}", out.notes);
    let v: serde_json::Value = serde_json::from_str(&out.stdout).unwrap();
    let set = PathBuf::from(v["path"].as_str().unwrap());
    assert_eq!(set, dir.join("data/20261102T210000Z-pr"));
    let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&set), 0o700);
    for f in [
        "train.jsonl",
        "valid.jsonl",
        "eval.jsonl",
        "eval-ranges.jsonl",
        "large.jsonl",
        "manifest.json",
    ] {
        assert_eq!(mode(&set.join(f)), 0o600, "{f}");
    }
    assert_eq!(v["kinds"]["pr_desc"]["eval_small"], 1);
    assert_eq!(v["kinds"]["pr_review"]["eval_small"], 1);
    // The candidates: small single commits kept, the CHANGELOG-only
    // commits dropped as docs, repeats counted, nothing large.
    let st = &v["per_repo"][&repo]["commits"];
    assert_eq!(st["cut"], 400, "{st}");
    assert!(st["small"].as_u64().unwrap() > 10, "{st}");
    assert!(st["docs_only"].as_u64().unwrap() > 0, "{st}");
    assert!(st["dup"].as_u64().unwrap() > 0, "{st}");
    assert_eq!(st["large"], 0, "{st}");
    assert_eq!(
        v["per_repo"][&repo]["releases"]["small"], 2,
        "{}",
        v["per_repo"]
    );
    assert_eq!(v["commit_candidates"]["small"], st["small"]);
    let lines: Vec<serde_json::Value> = std::fs::read_to_string(&prompts)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let eval_ranges = dataset_pr::read_ranges(
        &std::fs::read_to_string(set.join("eval-ranges.jsonl")).unwrap(),
        "e",
    )
    .unwrap();
    let eval_commits: HashSet<String> =
        eval_ranges.iter().flat_map(|x| x.commits.clone()).collect();
    assert!(!eval_commits.is_empty());
    let mut train = 0;
    let mut singles = 0;
    let mut sets: HashSet<(String, Vec<String>)> = HashSet::new();
    for l in lines.iter().filter(|l| l["set"] == "train") {
        train += 1;
        let tr = dataset_pr::read_ranges(&l["range"].to_string(), "p").unwrap();
        assert!(
            tr[0].commits.iter().all(|c| !eval_commits.contains(c)),
            "a train range overlaps the eval: {l}"
        );
        let mut set = tr[0].commits.clone();
        set.sort();
        assert!(
            sets.insert((l["kind"].as_str().unwrap().to_string(), set)),
            "one commit set, one item a kind: {l}"
        );
        let files = r
            .git(&["diff", "--name-only", &tr[0].base, &tr[0].head], ME)
            .unwrap();
        let files: Vec<&str> = files.lines().collect();
        assert!(!dataset_pr::docs_only(&files), "docs only: {l}");
        if l["range"]["origin"]["n"] == 1 && l["bucket"] == "small" {
            singles += 1;
        }
    }
    assert!(train > 0);
    assert!(singles > 0, "single commits are small PRs");
    // A gold reference for every eval item, one naming a file the diff lacks.
    let eval_lines: Vec<serde_json::Value> = std::fs::read_to_string(set.join("eval.jsonl"))
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(eval_lines.len(), 2);
    let gold = dir.join("gold.jsonl");
    let g: String = eval_lines
        .iter()
        .enumerate()
        .map(|(i, l)| {
            let text = if i == 0 {
                "Touches src/nowhere.rs and `ghost_fn`."
            } else {
                "A grounded note."
            };
            serde_json::json!({"id": l["id"], "answer": text}).to_string() + "\n"
        })
        .collect();
    std::fs::write(&gold, g).unwrap();
    let (mut inp, mut display) = io_pair();
    let mut io = Io {
        input: &mut inp,
        display: &mut display,
    };
    let out = run_verb(
        &env,
        &s(&[
            "eval",
            "--set",
            "pr",
            "--data",
            set.to_str().unwrap(),
            "--agent",
            "echo",
            "--agent",
            "reference",
            "--gold",
            gold.to_str().unwrap(),
            "--no-rate",
            "--json",
        ]),
        &mut io,
    );
    assert_eq!(out.code(), 0, "{:?}", out.notes);
    let shown = String::from_utf8(display).unwrap();
    assert!(
        !shown
            .split(|c: char| !c.is_alphanumeric())
            .any(|w| w == "echo" || w == "reference"),
        "blind: {shown}"
    );
    assert!(shown.contains("-- A --") && shown.contains("-- B --"));
    let v: serde_json::Value = serde_json::from_str(&out.stdout).unwrap();
    let items = v["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(
        items[0]["drafts"]["reference"]["ungrounded"],
        serde_json::json!(["ghost_fn", "src/nowhere.rs"])
    );
    assert_eq!(
        items[1]["drafts"]["reference"]["ungrounded"],
        serde_json::json!([])
    );
    assert_eq!(
        v["summary"]["reference"]["grounding"]["grounded_share"],
        0.5
    );
    assert!(
        v["summary"]["echo"]["grounding"]["drafts"]
            .as_u64()
            .unwrap()
            == 2
    );
    assert!(dir.join("evals/20261102T210000Z.json").exists());
    // `reference` without `--gold` is a usage error.
    let (mut inp, mut display) = io_pair();
    let mut io = Io {
        input: &mut inp,
        display: &mut display,
    };
    let out = run_verb(
        &env,
        &s(&[
            "eval",
            "--set",
            "pr",
            "--data",
            set.to_str().unwrap(),
            "--agent",
            "reference",
        ]),
        &mut io,
    );
    assert_eq!(out.code(), 2, "{:?}", out.notes);
    // `--max-items 4`: the repo stops after two small or mid ranges.
    let (mut inp, mut display) = io_pair();
    let mut io = Io {
        input: &mut inp,
        display: &mut display,
    };
    let out = run_verb(
        &env,
        &s(&[
            "dataset",
            "--set",
            "pr",
            "--repo",
            &repo,
            "--holdout",
            "1",
            "--no-releases",
            "--ranges",
            "60",
            "--max-items",
            "4",
            "--json",
        ]),
        &mut io,
    );
    assert_eq!(out.code(), 0, "{:?}", out.notes);
    let v: serde_json::Value = serde_json::from_str(&out.stdout).unwrap();
    let st = &v["per_repo"][&repo]["commits"];
    assert_eq!(st["cut"], 60, "{st}");
    assert_eq!(
        st["small"].as_u64().unwrap() + st["mid"].as_u64().unwrap(),
        2,
        "{st}"
    );
    assert!(st["not_reached"].as_u64().unwrap() > 0, "{st}");
    assert_eq!(v["max_items_per_repo"], 4);
    let _ = std::fs::remove_dir_all(&r.dir);
}

/// Prints one emitted prompt per kind (chat, pr_desc, pr_review) over the
/// fixtures, for the report: `cargo test -p kludge-core --bin kludge
/// dump_sample_prompts -- --ignored --nocapture`.
#[test]
#[ignore]
fn dump_sample_prompts() {
    let guides = sets::parse_train_guides(sets::TRAIN_GUIDES, "g").unwrap();
    let e = emb();
    let b = dataset_chat::build(
        Some(&e),
        &guides[..3],
        "g",
        &[],
        3,
        7,
        700,
        0.0,
        Questions::Queries,
    )
    .unwrap();
    println!("==== chat\n{}", dataset_chat::prompt_line(&b.examples[0]));
    let Some(r) = pr_repo("v4-dump") else {
        return;
    };
    let rt = tokio::runtime::Runtime::new().unwrap();
    let last = dataset_pr::commit_ranges(&r.dir, 7, 1)
        .unwrap()
        .pop()
        .unwrap();
    let [d, v] = dataset_pr::items_of(rt.handle(), &last, 400)
        .unwrap()
        .unwrap();
    for it in [d, v] {
        println!(
            "==== {} ({} {}, {} lines)\n-- system --\n{}\n-- user --\n{}",
            it.id,
            it.kind,
            it.bucket.word(),
            it.lines,
            it.system,
            it.prompt
        );
    }
    let _ = std::fs::remove_dir_all(&r.dir);
}
