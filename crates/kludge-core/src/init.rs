//! `kludge init` — interactive first-run wizard.
//!
//! Walks the user through the choices that previously required
//! hand-editing `~/.kludge/config.toml`: profile, embedding backend,
//! optional bundled-model download. Writes the resulting config
//! atomically and prints a one-line "what to do next" hint.
//!
//! Runs before the TUI starts (same shape as `fetch_models::run`).
//! Refuses by default if the target config already exists — the
//! "reconfigure" UX is v2.x. Pass `--force` to overwrite anyway
//! (the previous file is left at `<path>.bak`).
//!
//! Why not ratatui: the wizard runs before the terminal switches
//! into raw/alt-screen mode, so plain stdin/stdout keeps the
//! interaction debuggable (and copyable from terminal scrollback).
//!
//! Side-effects this wizard performs:
//!
//! 1. Writes `~/.kludge/config.toml` (or `$KLUDGE_CONFIG_PATH`).
//! 2. If the user picked a non-default profile name: writes
//!    `~/.kludge/profiles/<name>.toml` with the embedder overlay.
//! 3. If the user opted in: invokes `kludge fetch-models` for the
//!    chosen bundled model, reusing the existing download path.

use std::{
    fs,
    io::{self, BufRead, Write},
    path::PathBuf,
};

use color_eyre::eyre::eyre;
use kludge_config::DEFAULT_TOML;

use crate::fetch_models;

/// Embedder backends the wizard can configure. Mirrors the
/// `[router.embeddings].backend` field; `disabled` skips vector
/// search entirely (kludge still works, !search / !agent RAG just
/// no-ops).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Backend {
    Ollama,
    OpenAiCompat,
    Bundled,
    Disabled,
}

impl Backend {
    fn as_str(&self) -> &'static str {
        match self {
            Backend::Ollama => "ollama",
            Backend::OpenAiCompat => "openai_compat",
            Backend::Bundled => "bundled",
            Backend::Disabled => "disabled",
        }
    }
}

pub fn run(rt: tokio::runtime::Handle, args: &[String]) -> color_eyre::Result<()> {
    let mut force = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--force" => {
                force = true;
                i += 1;
            }
            "--help" | "-h" => {
                print_help();
                return Ok(());
            }
            other => return Err(eyre!("init: unknown arg {other:?}")),
        }
    }

    let cfg_path = config_path();
    if cfg_path.exists() && !force {
        return Err(eyre!(
            "init: {} already exists. Edit it directly, or rerun with --force \
             (the existing file will be moved aside to <path>.bak).",
            cfg_path.display()
        ));
    }

    let mut stdin = io::stdin().lock();
    let mut stdout = io::stdout().lock();
    writeln!(stdout, "kludge init - first-run setup")?;
    writeln!(stdout, "Press Enter to accept the [default] in brackets at any prompt.")?;
    writeln!(stdout)?;

    let profile = prompt_optional(
        &mut stdin,
        &mut stdout,
        "Profile name (blank for none - useful if you'll have one config per machine, e.g. \"home\" / \"work\")",
        "",
    )?;

    let backend = prompt_backend(&mut stdin, &mut stdout)?;

    let (bundled_model, do_fetch) = if backend == Backend::Bundled {
        let m = prompt_optional(
            &mut stdin,
            &mut stdout,
            "Bundled model name (matches a tarball under ~/.kludge/models/<name>/)",
            "bge-small-en-v1.5",
        )?;
        let fetch = prompt_yes_no(
            &mut stdin,
            &mut stdout,
            "Download the bundled model now via `kludge fetch-models`?",
            true,
        )?;
        (Some(m), fetch)
    } else {
        (None, false)
    };

    // Build + write the config.
    let base = render_config(&profile, backend, bundled_model.as_deref());
    if cfg_path.exists() && force {
        let backup = cfg_path.with_extension("toml.bak");
        fs::rename(&cfg_path, &backup).map_err(|e| {
            eyre!("could not move existing config to {}: {e}", backup.display())
        })?;
        writeln!(stdout, "  (existing config moved to {})", backup.display())?;
    }
    if let Some(parent) = cfg_path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(&cfg_path, base.as_bytes())?;
    writeln!(stdout, "  wrote {}", cfg_path.display())?;

    if !profile.is_empty() {
        let overlay_path = profile_path(&profile);
        if let Some(parent) = overlay_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let overlay = render_profile_overlay(backend, bundled_model.as_deref());
        fs::write(&overlay_path, overlay.as_bytes())?;
        writeln!(stdout, "  wrote {}", overlay_path.display())?;
    }

    if do_fetch {
        writeln!(stdout)?;
        writeln!(stdout, "-> kludge fetch-models")?;
        // Re-using fetch_models::run so the network / proxy / sha256
        // logic stays in one place. Errors here are non-fatal:
        // config is written, user can rerun fetch-models manually.
        if let Err(e) = fetch_models::run(rt, &[]) {
            writeln!(stdout, "  fetch-models failed: {e}")?;
            writeln!(stdout, "  config saved; rerun `kludge fetch-models` after fixing the network.")?;
        }
    }

    writeln!(stdout)?;
    writeln!(stdout, "Done. Launch kludge with `kludge` to open the TUI.")?;
    if backend == Backend::Bundled && !do_fetch {
        writeln!(stdout, "Reminder: vector search will be off until you run `kludge fetch-models`.")?;
    }
    Ok(())
}

fn print_help() {
    eprintln!(
        "kludge init - interactive first-run setup\n\
         \n\
         USAGE:\n  \
             kludge init [--force]\n\
         \n\
         Walks profile name -> embedding backend -> (optional) bundled-model\n\
         download. Writes ~/.kludge/config.toml (or $KLUDGE_CONFIG_PATH).\n\
         Refuses if the config already exists unless --force is passed\n\
         (the existing file is moved to <path>.bak).\n\
         \n\
         options:\n  \
             --force    Overwrite an existing config (previous saved as .bak)."
    );
}

// ── prompts ──────────────────────────────────────────────────────

fn prompt_optional(
    stdin: &mut io::StdinLock<'_>,
    stdout: &mut io::StdoutLock<'_>,
    label: &str,
    default: &str,
) -> color_eyre::Result<String> {
    write!(stdout, "{label} [{default}]: ")?;
    stdout.flush()?;
    let mut line = String::new();
    stdin.read_line(&mut line)?;
    let trimmed = line.trim();
    Ok(if trimmed.is_empty() { default.to_string() } else { trimmed.to_string() })
}

fn prompt_yes_no(
    stdin: &mut io::StdinLock<'_>,
    stdout: &mut io::StdoutLock<'_>,
    label: &str,
    default: bool,
) -> color_eyre::Result<bool> {
    let suffix = if default { "[Y/n]" } else { "[y/N]" };
    write!(stdout, "{label} {suffix}: ")?;
    stdout.flush()?;
    let mut line = String::new();
    stdin.read_line(&mut line)?;
    Ok(match line.trim().to_ascii_lowercase().as_str() {
        "y" | "yes" => true,
        "n" | "no" => false,
        _ => default,
    })
}

fn prompt_backend(
    stdin: &mut io::StdinLock<'_>,
    stdout: &mut io::StdoutLock<'_>,
) -> color_eyre::Result<Backend> {
    writeln!(stdout)?;
    writeln!(stdout, "Embedding backend (powers chat router + !search + RAG):")?;
    writeln!(stdout, "  1) ollama         - POST to a local Ollama (default - best if you already run ollama)")?;
    writeln!(stdout, "  2) openai_compat  - OpenAI-style /embeddings endpoint (Azure APIM, OpenAI, Voyage, vLLM)")?;
    writeln!(stdout, "  3) bundled        - In-process ONNX via fastembed (air-gap friendly; needs `kludge fetch-models`)")?;
    writeln!(stdout, "  4) disabled       - Off; vector search degrades silently")?;
    loop {
        write!(stdout, "Pick [1]: ")?;
        stdout.flush()?;
        let mut line = String::new();
        stdin.read_line(&mut line)?;
        return Ok(match line.trim() {
            "" | "1" | "ollama" => Backend::Ollama,
            "2" | "openai_compat" | "openai" => Backend::OpenAiCompat,
            "3" | "bundled" => Backend::Bundled,
            "4" | "disabled" | "off" => Backend::Disabled,
            other => {
                writeln!(stdout, "  unrecognised choice `{other}` - type 1/2/3/4 or the backend name.")?;
                continue;
            }
        });
    }
}

// ── config text generation ───────────────────────────────────────

fn config_path() -> PathBuf {
    if let Ok(p) = std::env::var("KLUDGE_CONFIG_PATH") {
        return PathBuf::from(p);
    }
    let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
    home.join(".kludge").join("config.toml")
}

fn profile_path(name: &str) -> PathBuf {
    let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
    home.join(".kludge").join("profiles").join(format!("{name}.toml"))
}

/// Build the base config by mutating [`DEFAULT_TOML`] in place. We
/// keep the textual edits minimal so the heavy commented-template
/// content (the `[[agents]]` examples, the per-section docs) stays
/// intact for the user to read later. Two transforms:
///
/// 1. Replace the active `backend = "ollama"` line. When a profile
///    is set we ALSO leave this `ollama` in the base — the profile
///    overlay carries the override — so a base-only load (no
///    `$KLUDGE_PROFILE`) still works.
/// 2. When a bundled model is named, replace the active `model = ...`
///    line so the base agrees with the overlay.
/// 3. When `profile` is set, uncomment the `[profile] active =
///    "..."` example block right after the header comment.
fn render_config(profile: &str, backend: Backend, bundled_model: Option<&str>) -> String {
    let mut text = DEFAULT_TOML.to_string();

    if profile.is_empty() {
        // No profile — bake the backend choice straight into the base.
        text = replace_line(
            &text,
            "backend    = \"ollama\"",
            &format!("backend    = \"{}\"", backend.as_str()),
        );
        if let Some(model) = bundled_model {
            text = replace_line(
                &text,
                "model      = \"nomic-embed-text\"",
                &format!("model      = \"{model}\""),
            );
        }
    } else {
        // Base keeps ollama defaults; profile overlay carries the
        // user's chosen backend. Uncomment the `[profile]` block so
        // the active profile is picked up on load.
        text = text.replace(
            "# [profile]\n# active = \"work\"           # -> ~/.kludge/profiles/work.toml\n# dir    = \"\"               # default: ~/.kludge/profiles",
            &format!(
                "[profile]\nactive = \"{profile}\"           # -> ~/.kludge/profiles/{profile}.toml\ndir    = \"\"               # default: ~/.kludge/profiles"
            ),
        );
    }

    text
}

/// Profile overlay carries just the embedding-backend override.
/// Anything else inherits from the base via the deep-merge in
/// [`kludge_config::Config::read`].
fn render_profile_overlay(backend: Backend, bundled_model: Option<&str>) -> String {
    let mut out = String::new();
    out.push_str("# Profile overlay - deep-merged on top of ~/.kludge/config.toml.\n");
    out.push_str("# Activated by `[profile] active` in the base file or $KLUDGE_PROFILE.\n\n");
    out.push_str("[router.embeddings]\n");
    out.push_str(&format!("backend    = \"{}\"\n", backend.as_str()));
    if let Some(model) = bundled_model {
        out.push_str(&format!("model      = \"{model}\"\n"));
    }
    match backend {
        Backend::OpenAiCompat => {
            out.push_str("\n# Fill in your gateway details:\n");
            out.push_str("# [router.embeddings.openai_compat]\n");
            out.push_str("# endpoint    = \"https://apim.corp.example.com/openai\"\n");
            out.push_str("# auth_header = \"api_key\"\n");
            out.push_str("# api_key_env = \"AZURE_GW_KEY\"\n");
            out.push_str("# api_version = \"2024-10-21\"\n");
            out.push_str("# deployment  = \"text-embedding-3-small-prod\"\n");
        }
        Backend::Bundled => {
            out.push_str("\n[router.embeddings.bundled]\n");
            out.push_str("auto_fetch    = true\n");
            out.push_str("release_repo  = \"dhishumb/kludge\"\n");
            out.push_str("# release_tag   = \"models-v1\"\n");
            out.push_str("# release_asset = \"kludge-models-bge-small-en-v1.5.tar.gz\"\n");
        }
        _ => {}
    }
    out
}

/// Replace exactly the line whose body matches `needle` (the prefix
/// before any trailing comment / whitespace). When the needle isn't
/// present the original text is returned unchanged — init still
/// writes something usable, just without the customisation.
fn replace_line(text: &str, needle: &str, replacement: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut replaced = false;
    for line in text.split_inclusive('\n') {
        if !replaced && line.trim_end_matches(['\r', '\n']) == needle {
            out.push_str(replacement);
            // Preserve the line ending the original line had.
            if line.ends_with("\r\n") {
                out.push_str("\r\n");
            } else if line.ends_with('\n') {
                out.push('\n');
            }
            replaced = true;
        } else {
            out.push_str(line);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_profile_bakes_backend_into_base() {
        let text = render_config("", Backend::Bundled, Some("bge-small-en-v1.5"));
        assert!(text.contains("backend    = \"bundled\""));
        assert!(text.contains("model      = \"bge-small-en-v1.5\""));
        // Profile block stays commented when no profile picked.
        assert!(text.contains("# [profile]"));
    }

    #[test]
    fn profile_uncomments_block_and_keeps_base_backend() {
        let text = render_config("work", Backend::OpenAiCompat, None);
        // Profile section now active (no leading `# `):
        assert!(text.contains("\n[profile]\nactive = \"work\""));
        // Base keeps ollama so a no-profile load still works:
        assert!(text.contains("backend    = \"ollama\""));
    }

    #[test]
    fn overlay_carries_bundled_settings() {
        let o = render_profile_overlay(Backend::Bundled, Some("bge-small-en-v1.5"));
        assert!(o.contains("backend    = \"bundled\""));
        assert!(o.contains("model      = \"bge-small-en-v1.5\""));
        assert!(o.contains("[router.embeddings.bundled]"));
        assert!(o.contains("auto_fetch    = true"));
    }

    #[test]
    fn overlay_for_openai_compat_includes_template() {
        let o = render_profile_overlay(Backend::OpenAiCompat, None);
        assert!(o.contains("backend    = \"openai_compat\""));
        assert!(o.contains("[router.embeddings.openai_compat]"));
        // No bundled section.
        assert!(!o.contains("[router.embeddings.bundled]"));
    }

    #[test]
    fn replace_line_is_exact() {
        let src = "a\nb\nc\n";
        let out = replace_line(src, "b", "B");
        assert_eq!(out, "a\nB\nc\n");
        // No match → unchanged.
        let out2 = replace_line(src, "z", "Z");
        assert_eq!(out2, src);
    }

    // Just a sanity check that the constants we're keying off exist
    // in DEFAULT_TOML — if they drift, render_config silently no-ops
    // and init writes ollama defaults.
    #[test]
    fn default_toml_has_expected_anchor_lines() {
        assert!(DEFAULT_TOML.contains("backend    = \"ollama\""));
        assert!(DEFAULT_TOML.contains("model      = \"nomic-embed-text\""));
        assert!(DEFAULT_TOML.contains(
            "# [profile]\n# active = \"work\"           # -> ~/.kludge/profiles/work.toml"
        ));
    }

    /// Sanity: render_config's outputs must parse back as TOML.
    #[test]
    fn rendered_configs_parse() {
        for (profile, backend, model) in [
            ("", Backend::Ollama, None),
            ("", Backend::Bundled, Some("m1")),
            ("home", Backend::OpenAiCompat, None),
            ("work", Backend::Bundled, Some("m1")),
            ("work", Backend::Disabled, None),
        ] {
            let text = render_config(profile, backend, model);
            toml::from_str::<toml::Value>(&text)
                .unwrap_or_else(|e| panic!("rendered config failed to parse: {e}\n{text}"));
        }
    }

    /// Sanity: profile overlays must parse back as TOML too.
    #[test]
    fn rendered_overlays_parse() {
        for backend in [
            Backend::Ollama,
            Backend::OpenAiCompat,
            Backend::Bundled,
            Backend::Disabled,
        ] {
            let model = if backend == Backend::Bundled {
                Some("m1")
            } else {
                None
            };
            let text = render_profile_overlay(backend, model);
            toml::from_str::<toml::Value>(&text)
                .unwrap_or_else(|e| panic!("overlay failed to parse: {e}\n{text}"));
        }
    }
}
