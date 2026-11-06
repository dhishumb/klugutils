#!/usr/bin/env bash
# Tests for scripts/install-lib.sh (7.1.1): the feature choice, the
# install.json record and the version check. Everything runs in a scratch
# HOME under $TMPDIR, with a fake `kludge` stub first on PATH; the real
# ~/.kludge, ~/.local/bin and the installer itself are never touched.
#
#   ./scripts/test-install-lib.sh        # exit 0 when every check passes

set -uo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
SCRATCH="$(mktemp -d "${TMPDIR:-/tmp}/kludge-install-lib.XXXXXX")"
trap 'rm -rf "$SCRATCH"' EXIT
export HOME="$SCRATCH/home"
mkdir -p "$HOME/.kludge" "$SCRATCH/bin"
export PATH="$SCRATCH/bin:$PATH"
unset KLUDGE_FEATURES

# shellcheck source=scripts/install-lib.sh
source "$REPO_ROOT/scripts/install-lib.sh"

FAILED=0
PASSED=0
check() {
    # check <name> <want> <got>
    if [[ "$2" == "$3" ]]; then
        PASSED=$((PASSED + 1))
    else
        printf 'FAIL %s\n  want: %s\n  got:  %s\n' "$1" "$2" "$3" >&2
        FAILED=1
    fi
}

JSON="$HOME/.kludge/install.json"

# 1. Nothing recorded, nothing passed: the default features.
select_features "" "$JSON"
check "default: features" "" "$SELECTED_FEATURES"
check "default: line" "features: default" "$(features_line)"

# 2. The last install's record.
printf '{"checkout": "/x", "installed_at": "2026-11-05T00:00:00Z", "features": ["agent-azure"]}\n' >"$JSON"
select_features "" "$JSON"
check "install.json: features" "agent-azure" "$SELECTED_FEATURES"
check "install.json: line" "features: agent-azure (from $JSON, the last install)" "$(features_line)"

# 3. KLUDGE_FEATURES beats the record.
KLUDGE_FEATURES="tab-http,bundled-llm" select_features "" "$JSON"
check "env: features" "tab-http,bundled-llm" "$SELECTED_FEATURES"
check "env: line" "features: tab-http,bundled-llm (from KLUDGE_FEATURES)" "$(features_line)"

# 4. --features beats KLUDGE_FEATURES, passed through as given.
KLUDGE_FEATURES="tab-http" select_features "agent-azure bundled-llm" "$JSON"
check "cli: features" "agent-azure bundled-llm" "$SELECTED_FEATURES"
check "cli: line" "features: agent-azure bundled-llm (from --features)" "$(features_line)"

# 5. A recorded empty list is the default, and says where it came from;
# a file without the key is no record.
printf '{"checkout": "/x", "features": []}\n' >"$JSON"
select_features "" "$JSON"
check "empty record: features" "" "$SELECTED_FEATURES"
check "empty record: line" "features: default (from $JSON, the last install)" "$(features_line)"
printf '{"checkout": "/x", "installed_at": "2026-11-05T00:00:00Z"}\n' >"$JSON"
select_features "" "$JSON"
check "pre-7.1.1 record: line" "features: default" "$(features_line)"

# 6. write_install_json: 0600, valid JSON, read back by recorded_features.
write_install_json "$JSON" "/src/k \"q\" \\b" "agent-azure, bundled-llm tab-db"
check "write: features read back" "agent-azure,bundled-llm,tab-db" "$(recorded_features "$JSON")"
check "write: mode" "600" "$(stat -f '%Lp' "$JSON" 2>/dev/null || stat -c '%a' "$JSON")"
if command -v python3 >/dev/null 2>&1; then
    check "write: valid JSON" '/src/k "q" \b|agent-azure,bundled-llm,tab-db' \
        "$(python3 -I -c 'import json,sys; d=json.load(open(sys.argv[1])); print(d["checkout"] + "|" + ",".join(d["features"]))' "$JSON")"
fi
write_install_json "$JSON" "" ""
check "write: tarball, default" "" "$(recorded_features "$JSON")"
check "write: no checkout key" "0" "$(grep -c checkout "$JSON")"

# 7. The version check, against a fake `kludge` on PATH.
cat >"$SCRATCH/Cargo.toml" <<'EOF'
[workspace]
members = ["crates/*"]

[workspace.package]
version = "7.1.1"
edition = "2024"

[package]
version = "0.0.1"
EOF
check "workspace version" "7.1.1" "$(workspace_version "$SCRATCH/Cargo.toml")"
fake_kludge() {
    printf '#!/bin/sh\necho ":(){:k|:l|:u|:d|:g|:e&};: %s"\n' "$1" >"$SCRATCH/bin/kludge"
    chmod 755 "$SCRATCH/bin/kludge"
}
fake_kludge 7.1.1
check "version: current" "0" "$(check_built_version kludge "$SCRATCH/Cargo.toml" 2>/dev/null; echo $?)"
fake_kludge 7.1.0
err="$(check_built_version kludge "$SCRATCH/Cargo.toml" 2>&1 >/dev/null)"
check "version: stale is refused" "1" "$(check_built_version kludge "$SCRATCH/Cargo.toml" 2>/dev/null; echo $?)"
check "version: one line" "version check: kludge is 7.1.0 but this checkout is 7.1.1 - not installing it" "$err"
printf '#!/bin/sh\nexit 1\n' >"$SCRATCH/bin/kludge"
check "version: a binary that does not run" \
    "version check: kludge is (did not run) but this checkout is 7.1.1 - not installing it" \
    "$(check_built_version kludge "$SCRATCH/Cargo.toml" 2>&1 >/dev/null)"
# The real checkout's Cargo.toml (read only) has a workspace version.
check "the checkout has a workspace version" "yes" \
    "$([[ -n "$(workspace_version "$REPO_ROOT/Cargo.toml")" ]] && echo yes || echo no)"

if (( FAILED )); then
    echo "test-install-lib: FAILED ($PASSED passed)" >&2
    exit 1
fi
echo "test-install-lib: ok ($PASSED checks)"
