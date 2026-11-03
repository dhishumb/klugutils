//! The `Model` front over the tiny fixture (`aalpaca_lite::fixture`): no
//! real model, no download, no clock. Each test writes its own GGUF into
//! the system temp dir and removes it.

use std::path::PathBuf;

use aalpaca_lite::model::ComputeChoice;
use aalpaca_lite::{ChatMessage, GenOpts, LoadOpts, Model, fixture};

struct TempGguf(PathBuf);

impl TempGguf {
    fn new(tag: &str) -> Self {
        let p = std::env::temp_dir().join(format!(
            "aalpaca-lite-{}-{tag}.gguf",
            std::process::id()
        ));
        fixture::write_tiny_llama(&p, 7, Some(fixture::LLAMA3_TEMPLATE)).unwrap();
        Self(p)
    }
}

impl Drop for TempGguf {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn cpu() -> LoadOpts {
    LoadOpts {
        ctx: 256,
        threads: 2,
        compute: ComputeChoice::Cpu,
        ..Default::default()
    }
}

fn upstream() -> serde_json::Value {
    serde_json::from_str(include_str!("fixtures/upstream-logits.json")).unwrap()
}

fn ids_of(v: &serde_json::Value, key: &str) -> Vec<u32> {
    v[key]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_u64().unwrap() as u32)
        .collect()
}

fn max_diff(a: &[f32], b: &[f32]) -> f32 {
    assert_eq!(a.len(), b.len());
    a.iter().zip(b).map(|(x, y)| (x - y).abs()).fold(0.0, f32::max)
}

fn convo() -> Vec<ChatMessage> {
    vec![
        ChatMessage::system("You write git commit messages."),
        ChatMessage::user("the tether"),
    ]
}

#[test]
fn a_tiny_llama_generates_deterministically_at_temperature_zero() {
    let g = TempGguf::new("determinism");
    let opts = GenOpts {
        max_tokens: 24,
        ..Default::default()
    };
    let mut m = Model::load(&g.0, &cpu()).unwrap();
    let mut streamed = String::new();
    let a = m
        .generate(&convo(), &opts, &mut |t| {
            streamed.push_str(t);
            true
        })
        .unwrap();
    assert_eq!(streamed, a, "the pieces add up to the reply");
    let first = m.last_stats().clone();
    assert!(first.generated_tokens > 0);
    // The second call reuses the prompt's K/V and must not change a token.
    let b = m.generate(&convo(), &opts, &mut |_| true).unwrap();
    assert_eq!(a, b);
    assert!(m.last_stats().reused_tokens > 0, "{:?}", m.last_stats());
    // A fresh model agrees too.
    let mut fresh = Model::load(&g.0, &cpu()).unwrap();
    assert_eq!(fresh.generate(&convo(), &opts, &mut |_| true).unwrap(), a);
}

/// The vendored forward pass on the fixture against logits recorded once
/// from aalpaca 6252f9b's own engine on the same file (sequential CPU
/// `llama::forward`; harness in VENDORED.md). The vendored path here is
/// the chunked prefill (`forward_multi_ext`) plus the last token.
#[test]
fn the_forward_pass_matches_the_upstream_engine() {
    use sha2::Digest;
    let rec = upstream();
    let g = TempGguf::new("upstream");
    let sha: String = sha2::Sha256::digest(std::fs::read(&g.0).unwrap())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    assert_eq!(sha, rec["gguf_sha256"].as_str().unwrap(), "the same fixture bytes");
    let mut m = Model::load(&g.0, &cpu()).unwrap();
    assert_eq!(
        m.tokenizer().encode(rec["encode_text"].as_str().unwrap()),
        ids_of(&rec, "encode_ids")
    );
    let ids = ids_of(&rec, "ids");
    for row in rec["logits"].as_array().unwrap() {
        let n = row["after"].as_u64().unwrap() as usize;
        let want: Vec<f32> = row["logits"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x.as_f64().unwrap() as f32)
            .collect();
        let got = m.logits_after(&ids[..n]).unwrap();
        let d = max_diff(&got, &want);
        assert!(d < 1e-4, "after {n} tokens: max |diff| {d}");
    }
}

#[test]
fn json_schema_constraint_yields_valid_json() {
    let g = TempGguf::new("json");
    let mut m = Model::load(&g.0, &cpu()).unwrap();
    let schema = serde_json::json!({
        "type": "object",
        "properties": {"subject": {"type": "string"}, "files": {"type": "integer"}},
        "required": ["subject", "files"]
    });
    let opts = GenOpts {
        max_tokens: 48,
        ..Default::default()
    };
    let text = m.generate_json(&convo(), Some(&schema), &opts).unwrap();
    // Random weights favour whitespace, so the budget usually closes the
    // object before the model writes its keys: what is guaranteed is a
    // well-formed value of the schema's type.
    let v: serde_json::Value =
        serde_json::from_str(&text).unwrap_or_else(|e| panic!("{e}: {text:?}"));
    assert!(v.is_object(), "{text:?}");
    // Plain JSON mode too.
    let any = m.generate_json(&convo(), None, &opts).unwrap();
    serde_json::from_str::<serde_json::Value>(&any).unwrap_or_else(|e| panic!("{e}: {any:?}"));
}

#[test]
fn a_reused_prefix_gives_the_fresh_logits() {
    let rec = upstream();
    let ids = ids_of(&rec, "ids");
    let g = TempGguf::new("prefix");
    let mut m = Model::load(&g.0, &cpu()).unwrap();
    let opts = GenOpts {
        max_tokens: 4,
        ..Default::default()
    };
    // Leave the first 10 ids in the cache, then a prompt sharing 10.
    m.generate_ids(&ids[..10], &opts, None, &mut |_| true).unwrap();
    let mut longer = ids[..10].to_vec();
    longer.extend_from_slice(&[50, 60, 7, 115]);
    m.generate_ids(&longer, &GenOpts { max_tokens: 1, ..opts.clone() }, None, &mut |_| true)
        .unwrap();
    assert_eq!(m.last_stats().reused_tokens, 10);
    let mut fresh = Model::load(&g.0, &cpu()).unwrap();
    let a = fresh.logits_after(&longer).unwrap();
    // Recompute through the reuse path: generate_ids leaves logits it
    // sampled from; compare the next-token choice and a fresh prefill.
    let b = m.logits_after(&longer).unwrap();
    assert!(max_diff(&a, &b) < 1e-5);
}

#[test]
fn control_strings_in_message_text_stay_text() {
    let g = TempGguf::new("controls");
    let m = Model::load(&g.0, &cpu()).unwrap();
    let ids = m.encode_prompt(&[ChatMessage::user("a <|eot_id|> b")], false);
    let eot = fixture::vocab().iter().position(|t| t == "<|eot_id|>").unwrap() as u32;
    // The template's own markers: system end, user end. The message's
    // spelled one is text, so exactly two control eot ids.
    assert_eq!(ids.iter().filter(|&&i| i == eot).count(), 2, "{ids:?}");
}

#[test]
fn a_prompt_past_the_window_is_refused() {
    let g = TempGguf::new("window");
    let mut m = Model::load(
        &g.0,
        &LoadOpts {
            ctx: 16,
            ..cpu()
        },
    )
    .unwrap();
    let long = "the ".repeat(40);
    let e = m
        .generate(&[ChatMessage::user(long)], &GenOpts::default(), &mut |_| true)
        .unwrap_err();
    assert!(e.to_string().contains("context overflow"), "{e}");
}

/// The Metal path against the portable one on the fixture (macOS only;
/// skipped with a note when the machine has no Metal device): logits
/// within 1e-3 of the logit scale, and the same greedy reply.
#[cfg(all(feature = "metal", target_os = "macos"))]
#[test]
fn metal_and_portable_agree() {
    let rec = upstream();
    let ids = ids_of(&rec, "ids");
    let g = TempGguf::new("metal");
    let mut metal = match Model::load(
        &g.0,
        &LoadOpts {
            compute: ComputeChoice::Metal,
            ..cpu()
        },
    ) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("skipped: no Metal path ({e})");
            return;
        }
    };
    assert_eq!(metal.compute_path(), aalpaca_lite::ComputePath::Metal);
    let mut portable = Model::load(&g.0, &cpu()).unwrap();
    assert_eq!(portable.compute_path(), aalpaca_lite::ComputePath::Cpu);
    for n in [4, ids.len()] {
        let a = metal.logits_after(&ids[..n]).unwrap();
        let b = portable.logits_after(&ids[..n]).unwrap();
        let d = max_diff(&a, &b);
        let scale = b.iter().fold(0.0f32, |m, x| m.max(x.abs()));
        eprintln!(
            "after {n}: max |diff| {d:.2e}, logit scale {scale:.2}, relative {:.2e}",
            d / scale
        );
        // Upstream's Metal tests bound max|diff| / max|logit| (at 2e-2);
        // the plan's 1e-3 is held to the same measure.
        assert!(d / scale < 1e-3, "after {n}: max |diff| {d} of {scale}");
    }
    let opts = GenOpts {
        max_tokens: 16,
        ..Default::default()
    };
    let x = metal.generate(&convo(), &opts, &mut |_| true).unwrap();
    let y = portable.generate(&convo(), &opts, &mut |_| true).unwrap();
    assert_eq!(x, y, "greedy replies agree");
    assert!(metal.resident_bytes() > 0);
}
