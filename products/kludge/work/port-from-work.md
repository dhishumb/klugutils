# Porting work changes back into kludge

Companion to `work/copilot-instructions.md` (which goes the other way:
home → work). This file is the **work → home** direction, where only
prose can cross.

## The shape of the problem

Three things make a naive "Claude, write me instructions" produce bad
output, and the prompts below are built to defeat each one:

1. **The work-side agent can't see this clone.** It will happily write
   "change line 412 of `app.rs`" against a tree that has since drifted.
   Fix: anchor everything to a shared baseline commit, and describe edit
   sites by *symbol*, never by line number.
2. **Round trips cost a day.** A spec that says "adjust as needed" burns
   a whole trip. Fix: the spec prompt forces the work agent to pre-answer
   the questions the home agent will ask.
3. **Commits ≠ changes.** Six weeks of work-tree churn is fixups and
   half-reverts. Fix: triage into *logical changes* first, port them one
   at a time in dependency order, and keep a ledger.

## Step 0 — make `origin/main` the shared clock

`github.com/dhishumb/kludge` is the common ancestor of both clones.

Never trust a hash written in this file — it goes stale the moment
either side commits (including commits to this file). Always read the
baseline live with the command below; the pasted block further down is
only a fallback for when the work box can't reach github.com.

**Before every porting round:** push home's `main` first, then at work run

    git fetch origin
    git log --oneline -1 origin/main

If that prints the same hash home just pushed, the work agent has an
*exact* picture of what home already has, and every instruction it writes
can be phrased as a delta against `origin/main`. No guessing, no stale
line numbers, no "you may already have this".

If the work box can't reach github.com, paste this instead and tell the
agent the baseline is unverified. **Regenerate it first** — the snapshot
below was accurate when written and probably isn't now:

    BASELINE: 162cc9f "chore: refresh Cargo.lock for toonsmith-storage-redb async deps"
    tags: v2.0.1, models-v1
    crates/: agent-azure-oauth agents buffer config core dap lsp storage
             tab-{api,db,editor,explorer,git,http,notes,toonsmith,yoink}
    kludge-core default features: tab-http tab-db tab-notes tab-toonsmith
             tab-yoink bundled-embeddings  (agent-azure is default-OFF)

Regenerate that block any time with:

    git log --oneline -1 origin/main; git tag --sort=-creatordate | head -3

---

## Prompt A — inventory (paste at work, once per round)

> You are helping me port changes out of this repo by description only —
> no source code leaves this machine. Your reader is a competent
> Rust/ratatui agent working in another clone of this same repo at commit
> BASE, which **cannot see your working tree** and cannot ask you a
> follow-up for at least a day.
>
> **1. Fix the baseline.** Run `git fetch origin` then
> `git log --oneline -1 origin/main`. If it prints `<BASE>`, use
> `origin/main` as BASE and say "baseline verified". Otherwise use the
> pasted baseline block and say "baseline UNVERIFIED".
>
> **2. Enumerate divergence.** Read the output of:
> `git status --porcelain`, `git log --oneline BASE..HEAD`,
> `git diff --stat BASE..HEAD`, and `git diff --stat` for unstaged work.
>
> **3. Group into LOGICAL CHANGES, not commits.** A logical change is one
> user-visible capability or one coherent refactor. Fold fixup commits
> into the change they fix; split a commit that did two unrelated things.
>
> **4. Emit exactly this manifest, and nothing else. No code.**
>
>     ## Port manifest — kludge @ <date>
>     Baseline: <hash> (verified / UNVERIFIED)
>     Totals: N logical changes, X files, +Y/-Z lines
>
>     ### C1 — <imperative title>
>     - Crates: <crate names>
>     - Files: <n> modified, <n> new
>     - Size: +<y>/-<z>
>     - User-visible: <one sentence a TUI user would notice, or "none — internal">
>     - Depends on: none | C3
>     - Work-only: no | yes — <the concept, never the internal system's name>
>     - Difficulty: trivial | mechanical | needs judgment
>     - Spec cost: <rough lines of spec this will need>
>
>     ### Recommended port order
>     <dependency order; cheapest first within a tier>
>
> **5. Then stop.** Do not write specs. I will ask for one change at a time.
>
> **Redaction rules, permanent, for everything you output from here on:**
> no source lines; no internal hostnames, URLs, ticket IDs, service names,
> or people's names. Rust *type signatures* and TOML/JSON *config keys*
> are allowed and wanted — they are interface, not implementation.

---

## Prompt B — one port spec (paste at work, once per change)

> Write the port spec for **C<N>** only. Your reader implements from this
> text alone and cannot ask you anything. Optimize for zero round trips.
>
>     ## C<N> — <title>
>
>     ### Why
>     2-4 sentences: the problem, and why this approach beat the obvious
>     alternative.
>
>     ### Behavior
>     What changes from the user's point of view. For TUI work: exact keys,
>     which pane/overlay, exact text rendered, and the empty / loading /
>     error case for each. Every new keybinding as a row:
>     key | mode or pane | action | what it previously did.
>
>     ### Surface changes
>     Exact signature of every new or changed public item, one per line —
>     new `TabAction` variants, trait methods (with defaults), struct
>     fields with types, serde attributes that matter, feature gates.
>
>     ### Files
>     Each path, new-or-modified, and its responsibility in one line.
>
>     ### Edit sites
>     Per modified file, one bullet per edit, anchored by SYMBOL not line
>     number — e.g. "in `App::handle_key`, the `KeyCode::Tab` arm: guard on
>     X before the existing Y". Describe control flow and data, not code.
>
>     ### Data / config
>     New `config.toml` / `keymaps.toml` / on-disk schema verbatim, with
>     defaults and the behavior when the key is absent.
>
>     ### Algorithms worth stating
>     Only where behavior doesn't imply implementation: ordering rule,
>     dedup key, cache invalidation, what runs on the worker vs the render
>     loop, exactly which error is surfaced where.
>
>     ### Gotchas
>     Everything that cost me more than ten minutes: borrow shapes that
>     forced a refactor, ratatui 0.30 layout quirks, an API that looks
>     right and isn't, a version pin that matters.
>
>     ### Work-only bits
>     What the home clone must stub, and the exact stub shape. Name the
>     concept, never the internal system.
>
>     ### Verify
>     `cargo test --workspace` and `cargo check -p kludge-core
>     --no-default-features`, plus numbered manual steps in the running
>     binary with the expected screen after each. List new tests by name
>     and what each asserts — not their code.
>
>     ### Anticipated questions
>     The five questions the implementing agent is most likely to ask me,
>     answered now.
>
> Rules: no "adjust as needed", "similar to", "you may want to" — state the
> decision. If you are unsure what the diff actually did, write
> **UNVERIFIED** on that line instead of guessing. Same redaction rules as
> the manifest prompt.

---

## Prompt C — apply it at home (paste to Claude here, with the spec)

> Port change C<N> into this repo from the spec below.
>
> - Implement it the kludge way — `CLAUDE.md` + the per-crate guide — not
>   literally. The spec describes a tree that diverged from ours; where
>   they conflict, prefer our current structure and say so.
> - One crate at a time, one commit per logical change.
> - Then: `cargo test --workspace`, `cargo check -p kludge-core
>   --no-default-features`, and run the binary for anything UI.
> - Finish with two lists: **(a) deviations** from the spec and why, and
>   **(b) QUESTIONS FOR WORK** — numbered, each answerable in one
>   sentence, that I'll carry back on the next trip.
> - Append the result to `work/PORTED.md`: C-id, title, commit sha, status.
>
> <paste spec>

The **QUESTIONS FOR WORK** list is the entire return payload. Keep it
short enough to retype.

---

## Fidelity dial

Pick the highest tier your policy actually allows — the prompts above are
written for tier 1, which is the sweet spot.

| Tier | What crosses | Use when |
| --- | --- | --- |
| 0 | Prose only, no signatures | Strict IP review on anything code-shaped |
| 1 | Prose + type signatures + config keys | **Default.** Interface is not implementation; it removes ~80% of the ambiguity for ~10% of the bytes |
| 2 | `git format-patch` | If plain text can cross freely, **stop reading this file** — a patch series beats any spec, and `git am` beats any reimplementation |

Worth checking before the next round: the `agent-azure` feature already
isolates the work-only code by design, so most of your diff is probably
kludge-the-OSS-project, not employer IP. If the restriction is policy
rather than a blocked channel, that split may be the argument that gets
you to tier 2 for everything except `crates/kludge-agent-azure-oauth/`.

## Ledger

Keep `work/PORTED.md` as the source of truth for what's landed, so a
half-finished round doesn't get redone:

    | C-id | Title | Spec received | Commit | Status |
    |------|-------|---------------|--------|--------|
    | C1   | ...   | 2026-09-15    | abc123 | done   |
    | C2   | ...   | 2026-09-15    | —      | blocked on Q3 |
