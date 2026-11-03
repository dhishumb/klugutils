//! KLUDGE-NEW: a tiny, deterministic llama GGUF for tests - 2 layers,
//! width 64, two query heads of 32 over one KV head (the Metal attention
//! kernels need head_dim % 32 == 0), a 264-token byte-level BPE vocabulary
//! with Llama 3's control tokens, random F32 weights from a seeded
//! xorshift. The same seed writes the same bytes, which is what lets
//! `tests::the_forward_pass_matches_the_upstream_engine` compare this
//! engine with logits recorded from aalpaca 6252f9b's on the same file.
//!
//! Hidden from the docs; tests in this crate and in kludge-agents use it.

use std::io;
use std::path::Path;

use aalpaca_gguf::{GgufArray, GgufValue, GgufWriter, TensorDesc, TensorKind, ValueType};

/// The fixture's shape.
pub const N_EMBD: usize = 64;
pub const N_LAYERS: usize = 2;
pub const N_HEADS: usize = 2;
pub const N_KV_HEADS: usize = 1;
pub const HEAD_DIM: usize = 32;
pub const FFN: usize = 128;
pub const CONTEXT: usize = 256;

/// The control tokens, in vocabulary order after the bytes and merges.
pub const SPECIALS: [&str; 5] = [
    "<|begin_of_text|>",
    "<|end_of_text|>",
    "<|start_header_id|>",
    "<|end_header_id|>",
    "<|eot_id|>",
];

/// A Llama 3-shaped chat template (enough for `ChatTemplate::detect`).
pub const LLAMA3_TEMPLATE: &str = "{{- bos_token }}{{- '<|start_header_id|>system<|end_header_id|>\\n\\n' }}{%- for message in messages %}{{- '<|start_header_id|>' + message['role'] + '<|end_header_id|>\\n\\n' + message['content'] | trim + '<|eot_id|>' }}{%- endfor %}{%- if add_generation_prompt %}{{- '<|start_header_id|>assistant<|end_header_id|>\\n\\n' }}{%- endif %}";

const MERGES: [(&str, &str); 3] = [("t", "h"), ("th", "e"), ("Ġ", "t")];

struct XorShift(u64);

impl XorShift {
    fn next_f32(&mut self) -> f32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        // 24 random bits in [-0.5, 0.5).
        ((x >> 40) as f32 / (1u64 << 24) as f32) - 0.5
    }
}

fn strings(items: Vec<String>) -> GgufValue {
    GgufValue::Array(GgufArray {
        item_type: ValueType::String,
        items: items.into_iter().map(GgufValue::String).collect(),
    })
}

/// The vocabulary: 256 byte tokens (GPT-2's byte-to-char map), the
/// merges' results, then [`SPECIALS`].
pub fn vocab() -> Vec<String> {
    let enc = aalpaca_tokenize::byte_map::byte_encoder();
    let mut v: Vec<String> = enc.iter().map(|c| c.to_string()).collect();
    for (a, b) in MERGES {
        v.push(format!("{a}{b}"));
    }
    v.extend(SPECIALS.iter().map(|s| s.to_string()));
    v
}

/// Write the fixture to `path`. `chat_template`: the template text to
/// carry (`None`: none).
pub fn write_tiny_llama(path: &Path, seed: u64, chat_template: Option<&str>) -> io::Result<()> {
    let vocab = vocab();
    let n_vocab = vocab.len();
    let id = |s: &str| vocab.iter().position(|t| t == s).unwrap_or(0) as u32;
    let mut types = vec![GgufValue::I32(1); n_vocab];
    for s in SPECIALS {
        types[id(s) as usize] = GgufValue::I32(3);
    }
    let mut meta: Vec<(String, GgufValue)> = vec![
        ("general.architecture".into(), GgufValue::String("llama".into())),
        ("general.name".into(), GgufValue::String("kludge-tiny".into())),
        ("llama.embedding_length".into(), GgufValue::U32(N_EMBD as u32)),
        ("llama.block_count".into(), GgufValue::U32(N_LAYERS as u32)),
        ("llama.attention.head_count".into(), GgufValue::U32(N_HEADS as u32)),
        ("llama.attention.head_count_kv".into(), GgufValue::U32(N_KV_HEADS as u32)),
        ("llama.feed_forward_length".into(), GgufValue::U32(FFN as u32)),
        ("llama.context_length".into(), GgufValue::U32(CONTEXT as u32)),
        ("llama.attention.layer_norm_rms_epsilon".into(), GgufValue::F32(1e-5)),
        ("llama.rope.freq_base".into(), GgufValue::F32(10_000.0)),
        ("tokenizer.ggml.model".into(), GgufValue::String("gpt2".into())),
        ("tokenizer.ggml.pre".into(), GgufValue::String("llama-bpe".into())),
        ("tokenizer.ggml.tokens".into(), strings(vocab.clone())),
        (
            "tokenizer.ggml.token_type".into(),
            GgufValue::Array(GgufArray {
                item_type: ValueType::I32,
                items: types,
            }),
        ),
        (
            "tokenizer.ggml.merges".into(),
            strings(MERGES.iter().map(|(a, b)| format!("{a} {b}")).collect()),
        ),
        ("tokenizer.ggml.bos_token_id".into(), GgufValue::U32(id(SPECIALS[0]))),
        ("tokenizer.ggml.eos_token_id".into(), GgufValue::U32(id(SPECIALS[4]))),
        ("tokenizer.ggml.eot_token_id".into(), GgufValue::U32(id(SPECIALS[4]))),
        ("tokenizer.ggml.add_bos_token".into(), GgufValue::Bool(true)),
    ];
    if let Some(t) = chat_template {
        meta.push(("tokenizer.chat_template".into(), GgufValue::String(t.into())));
    }
    let kv = N_KV_HEADS * HEAD_DIM;
    let q = N_HEADS * HEAD_DIM;
    let mut tensors: Vec<(TensorDesc, Vec<f32>)> = Vec::new();
    let mut rng = XorShift(seed.max(1));
    let mat = |name: String, n_in: usize, n_out: usize, scale: f32, rng: &mut XorShift| {
        let data: Vec<f32> = (0..n_in * n_out).map(|_| rng.next_f32() * scale).collect();
        (
            TensorDesc::new(name, &[n_in as u64, n_out as u64], TensorKind::F32),
            data,
        )
    };
    let norm = |name: String, n: usize, rng: &mut XorShift| {
        let data: Vec<f32> = (0..n).map(|_| 1.0 + rng.next_f32() * 0.1).collect();
        (TensorDesc::new(name, &[n as u64], TensorKind::F32), data)
    };
    tensors.push(mat("token_embd.weight".into(), N_EMBD, n_vocab, 1.0, &mut rng));
    for i in 0..N_LAYERS {
        tensors.push(norm(format!("blk.{i}.attn_norm.weight"), N_EMBD, &mut rng));
        tensors.push(mat(format!("blk.{i}.attn_q.weight"), N_EMBD, q, 0.3, &mut rng));
        tensors.push(mat(format!("blk.{i}.attn_k.weight"), N_EMBD, kv, 0.3, &mut rng));
        tensors.push(mat(format!("blk.{i}.attn_v.weight"), N_EMBD, kv, 0.3, &mut rng));
        tensors.push(mat(format!("blk.{i}.attn_output.weight"), q, N_EMBD, 0.3, &mut rng));
        tensors.push(norm(format!("blk.{i}.ffn_norm.weight"), N_EMBD, &mut rng));
        tensors.push(mat(format!("blk.{i}.ffn_gate.weight"), N_EMBD, FFN, 0.3, &mut rng));
        tensors.push(mat(format!("blk.{i}.ffn_up.weight"), N_EMBD, FFN, 0.3, &mut rng));
        tensors.push(mat(format!("blk.{i}.ffn_down.weight"), FFN, N_EMBD, 0.3, &mut rng));
    }
    tensors.push(norm("output_norm.weight".into(), N_EMBD, &mut rng));
    tensors.push(mat("output.weight".into(), N_EMBD, n_vocab, 1.0, &mut rng));

    let file = std::fs::File::create(path)?;
    let descs: Vec<TensorDesc> = tensors.iter().map(|(d, _)| d.clone()).collect();
    let mut w = GgufWriter::begin(io::BufWriter::new(file), &meta, descs)?;
    for (d, data) in &tensors {
        let bytes: Vec<u8> = data.iter().flat_map(|f| f.to_le_bytes()).collect();
        w.write_tensor(&d.name, &bytes)?;
    }
    let mut out = w.finish()?;
    io::Write::flush(&mut out)?;
    Ok(())
}
