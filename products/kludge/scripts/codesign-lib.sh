# Shared code-signing helpers, sourced by install.sh (and
# keychain-proof.sh). Not executable on its own. Ported from Pluck's
# scripts/codesign-lib.sh (the baseline pattern every dhishumb product
# shares); output is ASCII only.
#
# Why sign a binary nobody downloads? Since 7.0 the store
# (~/.kludge/kludge.db) is SQLCipher, keyed by a macOS Keychain item
# (service dev.dhishumb.kludge, account db-key). The item's ACL trusts
# the *code identity* of the binary that created it. An ad-hoc or
# unsigned binary gets a fresh cdhash every build, so after every rebuild
# the Keychain would prompt (or refuse) before kludge could open its own
# store. Signing with ONE stable self-signed certificate (created once,
# kept in the login keychain) gives every build the same designated
# requirement - but a self-signed binary has no team ID, so macOS still
# partitions the item by cdhash: each rebuild asks once ("Always Allow",
# the login password), which install.sh does in the foreground through
# `kludge db unlock`. The stable identity keeps that to one prompt per
# build and lets no other app sign itself as kludge. No paid Apple
# developer account is involved.
#
# Knobs, the first that applies wins:
#   KLUDGE_SKIP_CODESIGN=1       don't sign (the Keychain then prompts
#                                after each rebuild)
#   KLUG_SCRATCH=1               (8.8.0) a scratch install: an ad-hoc
#                                signature (`codesign --sign -`); no
#                                certificate is made, found or used
#   KLUDGE_CODESIGN_CERT=<name>  use this existing identity
#   SIGN_IDENTITY=<name>         (8.8.0) klugutils' one identity, which
#                                `klug` passes; never auto-created
#   otherwise                    "klugutils-codesign" when that identity
#                                exists (a Mac `klug identity create` has
#                                run on), else "kludge-codesign",
#                                auto-created when missing (as before)

KLUDGE_DEFAULT_CERT="kludge-codesign"
KLUG_SHARED_CERT="klugutils-codesign"

_cs_info() { printf '\033[36m>\033[0m %s\n' "$*"; }
_cs_ok()   { printf '\033[32m+\033[0m %s\n' "$*"; }
_cs_warn() { printf '\033[33m!\033[0m %s\n' "$*" >&2; }

# True if a code-signing identity named $1 is usable from the login keychain.
codesign_identity_exists() {
    security find-identity -p codesigning -v 2>/dev/null | grep -q "\"$1\""
}

# Create a self-signed code-signing certificate named $1 and trust it for
# code signing in the user domain (one Touch ID / password prompt).
# A subshell function: its EXIT trap removes the temp dir (0700, holding
# the private key and the p12) on every path - success, failure or a
# signal - without touching the caller's traps.
create_codesign_cert() (
    cert="$1"
    _cs_info "creating '$cert' self-signed code-signing cert (one-time)..."
    _cs_info "macOS may ask for your password to mark it as trusted."

    # The macOS-bundled LibreSSL produces a PKCS#12 that `security import`
    # accepts; Homebrew OpenSSL 3.x defaults don't without pinning algorithms.
    ossl="openssl"
    if [[ -x /usr/bin/openssl ]]; then ossl="/usr/bin/openssl"; fi

    tmpdir="$(mktemp -d)" || { _cs_warn "mktemp failed - cert NOT created"; exit 1; }
    trap 'rm -rf "$tmpdir"' EXIT
    trap 'exit 130' INT
    trap 'exit 143' TERM
    trap 'exit 129' HUP
    chmod 700 "$tmpdir"

    # keyUsage / extendedKeyUsage must be NON-critical or `find-identity`
    # flags "Invalid Key Usage for policy" and codesign refuses the cert.
    cat > "$tmpdir/openssl.cnf" <<EOF
[req]
distinguished_name = req_dn
prompt = no
x509_extensions = v3_codesign

[req_dn]
CN = $cert

[v3_codesign]
basicConstraints = CA:FALSE
keyUsage = digitalSignature
extendedKeyUsage = codeSigning
subjectKeyIdentifier = hash
EOF

    if ! "$ossl" req -x509 -newkey rsa:2048 -nodes -days 3650 \
            -keyout "$tmpdir/key.pem" -out "$tmpdir/cert.pem" \
            -config "$tmpdir/openssl.cnf" >/dev/null 2>&1; then
        _cs_warn "openssl req failed - cert NOT created"
        exit 1
    fi

    # An empty PKCS#12 password trips a long-standing "MAC verification
    # failed" bug in `security import`; use a fixed local-only one. The
    # bundle lives only in the 0700 temp dir, removed by the trap.
    p12_pass="kludge-codesign-installer"
    if ! "$ossl" pkcs12 -export \
            -inkey "$tmpdir/key.pem" -in "$tmpdir/cert.pem" \
            -out "$tmpdir/bundle.p12" \
            -password "pass:$p12_pass" -name "$cert" >/dev/null 2>&1; then
        _cs_warn "openssl pkcs12 failed - cert NOT created"
        exit 1
    fi

    login_kc="$HOME/Library/Keychains/login.keychain-db"
    # Only codesign may use the private key: `-T /usr/bin/codesign`, and
    # NO `-A` (any app) and NO `-T /usr/bin/security`. The store key's
    # Keychain item trusts whatever kludge-codesign signs; if any app
    # could use this signing key, any app could sign itself as kludge and
    # read the store key without a prompt. codesign asks once, on the
    # first signing - choose "Always Allow".
    if ! security import "$tmpdir/bundle.p12" \
            -k "$login_kc" -P "$p12_pass" \
            -T /usr/bin/codesign >/dev/null 2>&1; then
        _cs_warn "security import failed - cert NOT created"
        exit 1
    fi

    # Without trust, `find-identity -p codesigning -v` won't list it and
    # codesign refuses to sign with it. User-domain trust needs no sudo but
    # does prompt once.
    security add-trusted-cert -r trustRoot -p codeSign \
        -k "$login_kc" "$tmpdir/cert.pem" >/dev/null 2>&1 \
        || _cs_warn "trust setup didn't complete (re-run the installer to retry)"

    if codesign_identity_exists "$cert"; then
        _cs_ok "created '$cert' in your login keychain"
        exit 0
    fi
    _cs_warn "cert imported but not visible as a code-signing identity"
    exit 1
)

# Print the identity to sign with ("-" for an ad-hoc signature), creating
# the default one if needed. Prints nothing (and returns 1) when signing
# should be skipped.
resolve_codesign_identity() {
    if [[ "$(uname -s)" != "Darwin" ]]; then return 1; fi
    if [[ "${KLUDGE_SKIP_CODESIGN:-0}" == "1" ]]; then
        _cs_info "KLUDGE_SKIP_CODESIGN=1 - not signing" >&2
        return 1
    fi
    if [[ "${KLUG_SCRATCH:-0}" == "1" ]]; then
        _cs_info "KLUG_SCRATCH=1 - an ad-hoc signature, no certificate" >&2
        printf '%s\n' "-"
        return 0
    fi
    local cert
    if [[ -n "${KLUDGE_CODESIGN_CERT:-}" ]]; then
        cert="$KLUDGE_CODESIGN_CERT"
    elif [[ -n "${SIGN_IDENTITY:-}" ]]; then
        cert="$SIGN_IDENTITY"
    elif codesign_identity_exists "$KLUG_SHARED_CERT"; then
        cert="$KLUG_SHARED_CERT"
    else
        cert="$KLUDGE_DEFAULT_CERT"
    fi
    if ! codesign_identity_exists "$cert"; then
        if [[ "$cert" == "$KLUDGE_DEFAULT_CERT" ]]; then
            create_codesign_cert "$cert" >&2 || return 1
        else
            # The user named a cert explicitly; don't surprise them by
            # creating one under that name.
            _cs_info "no '$cert' code-signing identity in your login keychain - not signing" >&2
            return 1
        fi
    fi
    printf '%s\n' "$cert"
}

# Sign $1 (the kludge binary) with the resolved identity. Returns 0 on a
# successful stable-identity signature, 1 if signing was skipped or failed
# (the caller warns: the Keychain will prompt after each rebuild).
sign_for_keychain() {
    local target="$1"
    local cert
    cert="$(resolve_codesign_identity)" || return 1
    if [[ "$cert" == "-" ]]; then
        if codesign --force --sign - "$target" 2>/dev/null; then
            _cs_ok "signed $(basename "$target") ad-hoc (KLUG_SCRATCH=1)"
            return 0
        fi
        _cs_warn "ad-hoc codesign failed for $target"
        return 1
    fi
    _cs_info "codesign may ask once for access to the $cert key: choose Always Allow"
    if codesign --force --sign "$cert" "$target" 2>/dev/null; then
        _cs_ok "signed $(basename "$target") with '$cert' (klug grants the Keychain; by hand, a new build asks once: kludge db unlock)"
        # klug's Keychain grant (klugutils docs/plans/klug-one-password.md): in a
        # klug run, adds this build to the product's Keychain items so macOS
        # doesn't ask for them; a no-op (`:`) otherwise. Never fails the install.
        "${KLUG_GRANT:-:}" "$target" || true
        return 0
    fi
    _cs_warn "codesign failed for $target"
    return 1
}
