#!/usr/bin/env bash
# The installer's two config-file functions, taken out of scripts/install.sh
# word for word and run on scratch files (nothing is installed or started):
#
#   1. write_starter_config: a fresh install's config.toml is exactly what
#      `ply config-template` prints, 0600; a CLI that fails leaves no file
#      (half a config is worse than none: ply runs on its defaults) and is
#      a warning with exit 0;
#   2. write_config_example: config.example.toml written when missing,
#      rewritten when stale, untouched when equal; config.toml byte for
#      byte the same throughout; an unwritable folder and a CLI that fails
#      are a warning, a config that is itself config.example.toml a plain
#      line (nothing is wrong); each exits 0 with no file left behind.
#
# Then, when a ply is built in target/ (never the installed one), the same
# with the real `ply config-template`, in a scratch HOME that it must leave
# empty. The Rust tests (ply-config's template tests) prove what the
# starter and the example say; this proves the installer writes them.
#
# Usage: scripts/test-config-files.sh   (macOS or Linux)
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
INSTALL="$ROOT/scripts/install.sh"

pass() { printf '\033[32m✓\033[0m %s\n' "$*"; }
fail() {
    printf '\033[31m✗ %s\033[0m\n' "$*" >&2
    exit 1
}

T="$(mktemp -d "${TMPDIR:-/tmp}/plycf.XXXXXX")"
cleanup() {
    chmod -R u+w "$T" 2>/dev/null || true
    rm -rf "$T"
}
trap cleanup EXIT

for fn in write_starter_config write_config_example; do
    body="$(awk -v fn="$fn" '$0 ~ "^"fn"\\(\\) \\{" {on=1} on {print} on && /^\}/ {exit}' "$INSTALL")"
    [[ -n "$body" ]] || fail "no $fn() in $INSTALL"
    eval "$body"
done
info() { printf 'info: %s\n' "$*"; }
ok() { printf 'ok: %s\n' "$*"; }
warn() { printf 'warn: %s\n' "$*" >&2; }

mode_of() {
    case "$(uname -s)" in
        Darwin) stat -f %Lp "$1" ;;
        *) stat -c %a "$1" ;;
    esac
}
leftovers() {
    [[ -z "$(find "$1" -name '.config.example.toml.*' -o -name '.config.toml.new.*')" ]] ||
        fail "a temporary file was left in $1"
}

# A stand-in for `ply config-template [--example]`.
cli="$T/ply"
cat >"$cli" <<'EOF'
#!/bin/sh
[ "$1" = "config-template" ] || exit 2
[ -n "${CLI_FAILS:-}" ] && { printf '[font]\n'; exit 1; }
if [ "$2" = "--example" ]; then
    printf '# config.example.toml: rewritten by Ply\n# edits belong in config.toml\n\n[font]\n# size = 14.0\n'
else
    printf '[font]\n# size = 14.0\n'
fi
EOF
chmod +x "$cli"

# --- write_starter_config -----------------------------------------------

d="$T/fresh"
mkdir -p "$d"
write_starter_config "$cli" "$d/config.toml" >"$T/out" 2>&1
[[ "$(cat "$d/config.toml")" == "$("$cli" config-template)" ]] || fail "starter: not what config-template prints"
[[ "$(mode_of "$d/config.toml")" == 600 ]] || fail "starter: mode $(mode_of "$d/config.toml"), not 600"
grep -q '^ok: wrote default config' "$T/out" || fail "starter: not said: $(cat "$T/out")"
leftovers "$d"
pass "write_starter_config: config.toml is \`ply config-template\`, 0600"

rm "$d/config.toml"
CLI_FAILS=1 write_starter_config "$cli" "$d/config.toml" >"$T/out" 2>&1 || fail "starter, failing CLI: non-zero"
[[ ! -e "$d/config.toml" ]] || fail "starter, failing CLI: half a config written"
grep -q '^warn:' "$T/out" || fail "starter, failing CLI: no warning"
leftovers "$d"
pass "write_starter_config: a failing CLI is a warning, exit 0, no file"

# --- write_config_example -----------------------------------------------

want="$("$cli" config-template --example)"
d="$T/cfg"
mkdir -p "$d"
printf '[font]\nsize = 15   # mine\n' >"$d/config.toml"
cp "$d/config.toml" "$T/config.before"
same_config() { cmp -s "$d/config.toml" "$T/config.before" || fail "config.toml changed: $1"; }

write_config_example "$cli" "$d/config.toml" >"$T/out" 2>&1
[[ "$(cat "$d/config.example.toml")" == "$want" ]] || fail "missing: not written"
[[ "$(mode_of "$d/config.example.toml")" == 600 ]] || fail "missing: mode $(mode_of "$d/config.example.toml"), not 600"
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

printf 'keep' >"$T/elsewhere"
rm "$d/config.example.toml"
ln -s "$T/elsewhere" "$d/config.example.toml"
write_config_example "$cli" "$d/config.toml" >"$T/out" 2>&1
[[ "$(cat "$T/elsewhere")" == keep ]] || fail "link: written through"
[[ ! -L "$d/config.example.toml" && "$(cat "$d/config.example.toml")" == "$want" ]] || fail "link: not replaced"
same_config "link"
pass "write_config_example: a link at the example is replaced, not followed"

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

# --- with the real `ply config-template` --------------------------------

real=""
for cand in "$ROOT/target/debug/ply" "$ROOT/target/release/ply"; do
    if [[ -x "$cand" ]] && "$cand" config-template >/dev/null 2>&1; then real="$cand"; break; fi
done
if [[ -z "$real" ]]; then
    printf 'skipped: no ply with config-template in target/ (cargo build -p ply-gui)\n'
    exit 0
fi
H="$T/home"
mkdir -p "$H"
d="$H/.klugutils/data/ply"
mkdir -p "$d"
HOME="$H" KLUG_HOME="$H/.klugutils" write_starter_config "$real" "$d/config.toml" >"$T/out" 2>&1
HOME="$H" KLUG_HOME="$H/.klugutils" write_config_example "$real" "$d/config.toml" >>"$T/out" 2>&1
[[ "$(cat "$d/config.toml")" == "$("$real" config-template)" ]] || fail "real: the starter differs"
[[ "$(cat "$d/config.example.toml")" == "$("$real" config-template --example)" ]] || fail "real: the example differs"
grep -q '^preset = "dracula" ' "$d/config.toml" || fail "real: the starter's dracula line is not live"
grep -q '^# preset = "ply" ' "$d/config.example.toml" || fail "real: the example's preset line is not commented"
left="$(cd "$H" && find . -mindepth 1 | LC_ALL=C sort | tr '\n' ' ')"
[[ "$left" == "./.klugutils ./.klugutils/data ./.klugutils/data/ply ./.klugutils/data/ply/config.example.toml ./.klugutils/data/ply/config.toml " ]] ||
    fail "real: config-template touched HOME: $left"
HOME="$H" "$real" config-template --bogus >/dev/null 2>"$T/err" && fail "real: --bogus accepted"
grep -q 'only --example' "$T/err" || fail "real: --bogus not explained: $(cat "$T/err")"
pass "with $(basename "$(dirname "$real")")/ply: the starter and the example are config-template's, HOME untouched"
