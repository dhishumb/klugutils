# shellcheck shell=bash
# Build helpers sourced by install.sh (7.1.1) and tested by
# scripts/test-install-lib.sh on a scratch HOME. Not executable on its
# own. Output is ASCII only.
#
# What they settle:
#   - which cargo features the release build gets (select_features), in
#     this order: --features <list>, then $KLUDGE_FEATURES (both passed
#     through as given), then the features the last install recorded in
#     ~/.kludge/install.json, then the default features;
#   - that the binary about to be installed is this checkout's version
#     (check_built_version), so a stale target/release/kludge from an
#     older checkout is never installed silently;
#   - install.json itself (write_install_json): the checkout (for the
#     update check) and the features, as `"features": [...]`.

# The workspace version in <cargo_toml>'s [workspace.package].
workspace_version() {
    awk '
        /^\[workspace\.package\]/ { inpkg = 1; next }
        /^\[/ { inpkg = 0 }
        inpkg && /^version[[:space:]]*=/ {
            sub(/^version[[:space:]]*=[[:space:]]*"/, "")
            sub(/".*$/, "")
            print
            exit
        }
    ' "$1"
}

# The version `<bin> --version` prints (its last word); empty when it
# does not run.
binary_version() {
    "$1" --version 2>/dev/null | awk '{ print $NF; exit }'
}

# 0 when <bin> is <cargo_toml>'s workspace version; else one line on
# stderr naming both, and 1.
check_built_version() {
    local bin="$1" cargo_toml="$2" want got
    want="$(workspace_version "$cargo_toml")"
    got="$(binary_version "$bin")"
    if [[ -z "$want" ]]; then
        printf 'version check: no [workspace.package] version in %s\n' "$cargo_toml" >&2
        return 1
    fi
    if [[ "$got" != "$want" ]]; then
        printf 'version check: %s is %s but this checkout is %s - not installing it\n' \
            "$bin" "${got:-(did not run)}" "$want" >&2
        return 1
    fi
}

# The features install.json at <path> recorded, comma-separated; prints
# nothing and returns 1 when the file or its "features" key is missing
# (an empty list is recorded, prints nothing, returns 0).
recorded_features() {
    local path="$1" line list
    [[ -f "$path" ]] || return 1
    line="$(tr -d '\n' <"$path")"
    case "$line" in
        *'"features"'*) ;;
        *) return 1 ;;
    esac
    list="$(printf '%s' "$line" | sed -n 's/.*"features"[[:space:]]*:[[:space:]]*\[\([^]]*\)\].*/\1/p')"
    printf '%s' "$list" | tr -d '"[:space:]'
}

# Choose the build's features. <cli> is what --features gave ("" when it
# was not passed), <install_json> the last install's record. Sets
# SELECTED_FEATURES (as given; "" = the default features) and
# FEATURES_SOURCE (a phrase for the `features:` line).
select_features() {
    local cli="$1" install_json="$2" rec
    if [[ -n "$cli" ]]; then
        SELECTED_FEATURES="$cli"
        FEATURES_SOURCE="from --features"
    elif [[ -n "${KLUDGE_FEATURES:-}" ]]; then
        SELECTED_FEATURES="$KLUDGE_FEATURES"
        FEATURES_SOURCE="from KLUDGE_FEATURES"
    elif rec="$(recorded_features "$install_json")"; then
        SELECTED_FEATURES="$rec"
        FEATURES_SOURCE="from $install_json, the last install"
    else
        SELECTED_FEATURES=""
        FEATURES_SOURCE=""
    fi
}

# The one `features:` line: `features: agent-azure (from --features)`,
# `features: default`.
features_line() {
    if [[ -n "$SELECTED_FEATURES" ]]; then
        printf 'features: %s (%s)\n' "$SELECTED_FEATURES" "$FEATURES_SOURCE"
    elif [[ -n "$FEATURES_SOURCE" ]]; then
        printf 'features: default (%s)\n' "$FEATURES_SOURCE"
    else
        printf 'features: default\n'
    fi
}

# A JSON string's body for <s> (backslash and double quote escaped).
_json_escape() {
    local s="${1//\\/\\\\}"
    printf '%s' "${s//\"/\\\"}"
}

# Write <path> (0600): {"checkout", "installed_at", "features"}. <checkout>
# may be "" (a release tarball: no checkout recorded); <features> is the
# comma- or space-separated list ("" = the default features).
write_install_json() {
    local path="$1" checkout="$2" features="$3" items="" f
    local IFS=$', \t'
    for f in $features; do
        [[ -n "$f" ]] || continue
        items="${items:+$items, }\"$(_json_escape "$f")\""
    done
    (
        umask 077
        if [[ -n "$checkout" ]]; then
            printf '{"checkout": "%s", "installed_at": "%s", "features": [%s]}\n' \
                "$(_json_escape "$checkout")" "$(date -u +%Y-%m-%dT%H:%M:%SZ)" "$items" >"$path"
        else
            printf '{"installed_at": "%s", "features": [%s]}\n' \
                "$(date -u +%Y-%m-%dT%H:%M:%SZ)" "$items" >"$path"
        fi
    )
    chmod 600 "$path"
}
