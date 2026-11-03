//! PROBE (ignored): a real GGUF named by `$AALPACA_LITE_GGUF`, read-only.
//! `cargo test --release -p aalpaca-lite --test real -- --ignored --nocapture`

use aalpaca_lite::model::ComputeChoice;
use aalpaca_lite::{ChatMessage, GenOpts, LoadOpts, Model};

/// This process's RSS in MB (`ps`; a probe, not a test).
fn rss_mb() -> u64 {
    let out = std::process::Command::new("ps")
        .args(["-o", "rss=", "-p", &std::process::id().to_string()])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).trim().parse::<u64>().unwrap_or(0) / 1024
}

/// PROBE (ignored): what stays resident after a model is dropped, by
/// window size: `$AALPACA_LITE_GGUF`, Metal unless `AALPACA_LITE_COMPUTE=cpu`.
#[test]
#[ignore]
fn probe_rss_after_drop() {
    let Ok(path) = std::env::var("AALPACA_LITE_GGUF") else {
        eprintln!("skipped: set AALPACA_LITE_GGUF");
        return;
    };
    let compute = match std::env::var("AALPACA_LITE_COMPUTE").as_deref() {
        Ok("cpu") => ComputeChoice::Cpu,
        _ => ComputeChoice::Auto,
    };
    for ctx in [1024usize, 8192] {
        let before = rss_mb();
        let dev0 = aalpaca_lite::memory::process_device_bytes() >> 20;
        let mut m = Model::load(
            std::path::Path::new(&path),
            &LoadOpts {
                ctx,
                compute,
                ..Default::default()
            },
        )
        .unwrap();
        // `AALPACA_LITE_LONG=1`: a ~1,500-token prompt (the chunked
        // prefill over most of a commit prompt's length).
        let prompt = if std::env::var_os("AALPACA_LITE_LONG").is_some() {
            "the change ".repeat(if ctx > 2048 { 700 } else { 300 })
        } else {
            "Say hello.".to_string()
        };
        m.generate(
            &[ChatMessage::user(prompt)],
            &GenOpts {
                max_tokens: 8,
                ..Default::default()
            },
            &mut |_| true,
        )
        .unwrap();
        let loaded = rss_mb();
        let dev1 = aalpaca_lite::memory::process_device_bytes() >> 20;
        let res = m.resident_bytes() >> 20;
        drop(m);
        let after = rss_mb();
        let dev2 = aalpaca_lite::memory::process_device_bytes() >> 20;
        std::thread::sleep(std::time::Duration::from_secs(3));
        let later = rss_mb();
        eprintln!(
            "ctx {ctx}: rss before {before} MB, loaded {loaded} MB (model says {res} MB), after drop {after} MB, 3 s later {later} MB; metal live bytes {dev0} -> {dev1} -> {dev2} MB"
        );
    }
}

#[test]
#[ignore]
fn probe_real_model_smoke() {
    let Ok(path) = std::env::var("AALPACA_LITE_GGUF") else {
        eprintln!("skipped: set AALPACA_LITE_GGUF");
        return;
    };
    let compute = match std::env::var("AALPACA_LITE_COMPUTE").as_deref() {
        Ok("cpu") => ComputeChoice::Cpu,
        Ok("metal") => ComputeChoice::Metal,
        _ => ComputeChoice::Auto,
    };
    let t0 = std::time::Instant::now();
    let mut m = Model::load(
        std::path::Path::new(&path),
        &LoadOpts {
            compute,
            ..Default::default()
        },
    )
    .unwrap();
    eprintln!(
        "load {:?} on {} template {} resident {} MB",
        t0.elapsed(),
        m.compute_path().as_str(),
        m.template(),
        m.resident_bytes() >> 20
    );
    let msgs = vec![
        ChatMessage::system("You write git commit messages. Output only the message."),
        ChatMessage::user(
            "Write a commit message for the staged change.\n\n=== DIFF ===\n```diff\ndiff --git a/src/lib.rs b/src/lib.rs\n--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -1,3 +1,3 @@\n-pub const RETRIES: u32 = 5;\n+pub const RETRIES: u32 = 3;\n```",
        ),
    ];
    for i in 0..2 {
        let text = m
            .generate(
                &msgs,
                &GenOpts {
                    max_tokens: 80,
                    ..Default::default()
                },
                &mut |_| true,
            )
            .unwrap();
        let s = m.last_stats();
        eprintln!(
            "run {i}: prompt {} (reused {}), {} tokens, prefill {:?} ({:.0} tok/s), first {:?}, decode {:.1} tok/s, total {:?}\n{text}\n---",
            s.prompt_tokens,
            s.reused_tokens,
            s.generated_tokens,
            s.prefill,
            s.prefill_tps(),
            s.first_token,
            s.decode_tps(),
            s.total
        );
    }
}
