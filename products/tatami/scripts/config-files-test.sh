#!/usr/bin/env bash
# The installer's two config-file functions, taken out of scripts/install.sh
# and run on scratch files (nothing is built, installed or started):
#
#   1. migrate_config: the 1.x / 2.0-2.1 starter lines, unedited, move to
#      today's defaults; the new_window line becomes `new_window = "ask"`
#      (before, it became the pre-2.0 `tile` starter line, which the parser
#      reads as "ask" with a warning on every load); an edited line stays;
#   2. write_config_example: config.example.toml written when missing,
#      rewritten when stale, untouched when equal; config.toml byte for
#      byte the same throughout; an unwritable folder, a CLI that fails and
#      a config that is itself config.example.toml are a warning and exit
#      0, with no file left behind.
#
# The Rust test the_installers_new_window_migration_ends_on_a_line_that_means_it
# parses the line migrate_config writes; this one checks sed writes it.
#
# Usage: scripts/config-files-test.sh   (macOS or Linux)
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
INSTALL="$ROOT/scripts/install.sh"

pass() { printf '\033[32m✓\033[0m %s\n' "$*"; }
fail() {
    printf '\033[31m✗ %s\033[0m\n' "$*" >&2
    exit 1
}

T="$(mktemp -d "${TMPDIR:-/tmp}/tcf.XXXXXX")"
cleanup() {
    chmod -R u+w "$T" 2>/dev/null || true
    rm -rf "$T"
}
trap cleanup EXIT

# The functions, word for word, plus what they call.
LINUX=0 # read by sed_inplace
[[ "$(uname -s)" == "Linux" ]] && LINUX=1
export LINUX
for fn in sed_inplace migrate_config write_config_example; do
    body="$(awk -v fn="$fn" '$0 ~ "^"fn"\\(\\) \\{" {on=1} on {print} on && /^\}/ {exit}' "$INSTALL")"
    [[ -n "$body" ]] || fail "no $fn() in $INSTALL"
    eval "$body"
done
info() { printf 'info: %s\n' "$*"; }
ok() { printf 'ok: %s\n' "$*"; }
warn() { printf 'warn: %s\n' "$*" >&2; }

# --- migrate_config -----------------------------------------------------

f="$T/old.toml"
cat >"$f" <<'EOF'
[layout]
default = "h_tiles"          # i3: windows side by side; h_accordion stacks them
attach = "master"            # a new window becomes the master (dwm); "stack" puts it atop the stack
[workspaces]
new_window = "own-workspace"  # each new window gets a workspace of its own; "tile" opens it beside the others
EOF
migrate_config "$f" >"$T/out"
grep -q '^default = "h_master" ' "$f" || fail "migrate: h_tiles line not moved: $(cat "$f")"
grep -q '^attach = "stack" ' "$f" || fail "migrate: attach line not moved: $(cat "$f")"
line="$(grep '^new_window' "$f")"
[[ "$line" == 'new_window = "ask"            # the first window of a program gets a workspace of its own and a chooser; "own-workspace" or "tile" (config.example.toml says more)' ]] ||
    fail "migrate: new_window became: $line"
grep -q 'new_window = "ask"' "$T/out" || fail "migrate: the message does not say ask: $(cat "$T/out")"
grep -q '"tile")' "$T/out" && fail "migrate: the message still says tile: $(cat "$T/out")"
pass "migrate_config: the old starter lines move to today's defaults; new_window says \"ask\""

cp "$f" "$T/again"
migrate_config "$f" >"$T/out"
cmp -s "$f" "$T/again" || fail "migrate: a second run changed the file"
[[ ! -s "$T/out" ]] || fail "migrate: a second run said something: $(cat "$T/out")"
pass "migrate_config: a second run changes and says nothing"

printf '[workspaces]\nnew_window = "own-workspace"   # mine\n' >"$T/mine.toml"
cp "$T/mine.toml" "$T/mine.before"
migrate_config "$T/mine.toml" >/dev/null
cmp -s "$T/mine.toml" "$T/mine.before" || fail "migrate: an edited line was changed"
pass "migrate_config: an edited new_window line stays"

# --- write_config_example -----------------------------------------------

# A stand-in for `tatami config-template --example`.
cli="$T/tatami"
cat >"$cli" <<'EOF'
#!/bin/sh
[ "$1 $2" = "config-template --example" ] || exit 2
[ -n "${CLI_FAILS:-}" ] && exit 1
printf '# config.example.toml: rewritten by Tatami\n# edits belong in config.toml\n\n[gaps]\ninner = 8\n'
EOF
chmod +x "$cli"
want="$("$cli" config-template --example)"

d="$T/cfg"
mkdir -p "$d"
printf '[gaps]\ninner = 3   # mine\n' >"$d/config.toml"
cp "$d/config.toml" "$T/config.before"
same_config() { cmp -s "$d/config.toml" "$T/config.before" || fail "config.toml changed: $1"; }
leftovers() { [[ -z "$(find "$1" -name '.config.example.toml.*')" ]] || fail "a temporary file was left in $1"; }

write_config_example "$cli" "$d/config.toml" >"$T/out" 2>&1
[[ "$(cat "$d/config.example.toml")" == "$want" ]] || fail "missing: not written"
case "$(uname -s)" in
    Darwin) mode="$(stat -f %Lp "$d/config.example.toml")" ;;
    *) mode="$(stat -c %a "$d/config.example.toml")" ;;
esac
[[ "$mode" == 600 ]] || fail "missing: mode $mode, not 600"
same_config "written"
leftovers "$d"
pass "write_config_example: missing → written (0600), config.toml untouched"

touch -t 202001010000 "$d/config.example.toml"
before="$(/bin/ls -li "$d/config.example.toml")"
write_config_example "$cli" "$d/config.toml" >"$T/out" 2>&1
[[ "$(/bin/ls -li "$d/config.example.toml")" == "$before" ]] || fail "equal: the file was rewritten"
[[ ! -s "$T/out" ]] || fail "equal: said something: $(cat "$T/out")"
same_config "equal"
leftovers "$d"
pass "write_config_example: equal → untouched, nothing said"

printf '# an older template\n' >"$d/config.example.toml"
write_config_example "$cli" "$d/config.toml" >"$T/out" 2>&1
[[ "$(cat "$d/config.example.toml")" == "$want" ]] || fail "stale: not rewritten"
same_config "stale"
leftovers "$d"
pass "write_config_example: stale → rewritten"

rm "$d/config.example.toml"
CLI_FAILS=1 write_config_example "$cli" "$d/config.toml" >"$T/out" 2>&1 || fail "failing CLI: non-zero"
[[ ! -e "$d/config.example.toml" ]] || fail "failing CLI: a file was written"
grep -q '^warn:' "$T/out" || fail "failing CLI: no warning"
same_config "failing CLI"
leftovers "$d"
pass "write_config_example: a failing CLI is a warning, exit 0, no file"

ro="$T/ro"
mkdir -p "$ro"
cp "$T/config.before" "$ro/config.toml"
chmod 500 "$ro"
write_config_example "$cli" "$ro/config.toml" >"$T/out" 2>&1 || fail "unwritable: non-zero"
grep -q '^warn:' "$T/out" || fail "unwritable: no warning: $(cat "$T/out")"
chmod 700 "$ro"
[[ ! -e "$ro/config.example.toml" ]] || fail "unwritable: a file appeared"
cmp -s "$ro/config.toml" "$T/config.before" || fail "unwritable: config.toml changed"
leftovers "$ro"
pass "write_config_example: an unwritable folder is a warning, exit 0"

odd="$T/odd"
mkdir -p "$odd"
cp "$T/config.before" "$odd/config.example.toml"
write_config_example "$cli" "$odd/config.example.toml" >"$T/out" 2>&1 || fail "config is the example: non-zero"
cmp -s "$odd/config.example.toml" "$T/config.before" || fail "config is the example: it was replaced"
ln -s "$odd/config.example.toml" "$odd/config.toml"
write_config_example "$cli" "$odd/config.toml" >"$T/out" 2>&1 || fail "config links to the example: non-zero"
cmp -s "$odd/config.example.toml" "$T/config.before" || fail "config links to the example: it was replaced"
pass "write_config_example: a config that is config.example.toml is never replaced"
