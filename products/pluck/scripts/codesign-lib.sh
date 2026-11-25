# Shared code-signing helpers, sourced by install.sh / bundle-app.sh /
# make-dmg.sh. Not executable on its own.
#
# Why sign at all, for a private app nobody downloads from the internet?
# Two macOS subsystems key on the *code identity* of the binary:
#
#   - TCC (Accessibility, which Pluck needs to synthesize ⌘V). An ad-hoc
#     or unsigned binary gets a fresh cdhash every build, so every upgrade
#     silently loses the Accessibility grant and the user has to toggle it
#     off and on again in System Settings.
#   - Keychain ACLs. Secrets saved with ⌘E are keychain items whose ACL
#     names the creating app. A rebuilt binary is a different app, so the
#     values become unreadable (the 1.0.x "re-save your secrets after an
#     upgrade" limitation).
#
# Signing with ONE stable self-signed certificate (created once, kept in
# the login keychain) gives every build the same designated requirement,
# so both grants survive upgrades. Nothing here needs a paid Apple
# developer account.
#
# Knobs:
#   PLUCK_SKIP_CODESIGN=1       don't sign (falls back to ad-hoc in make-dmg)
#   PLUCK_CODESIGN_CERT=<name>  use an existing identity (wins over all below)
#   SIGN_IDENTITY=<name>        the klugutils-wide knob: the identity every
#                               product's installer signs with (klug sets it)
#   KLUG_SCRATCH=1              a scratch-HOME install: ad-hoc signing (-),
#                               no certificate looked up or created
#
# Without either name (3.34.0): "klugutils-codesign" when that identity
# exists (`klug identity create`, one certificate for every product), else
# "pluck-codesign", created on first use as before, so a Mac that has not
# moved to klugutils signs as it always did.
#
# "pluck-codesign" was the default from 3.1.0. Builds up to 3.0.0
# were signed with "hoarder-codesign"; that certificate can be deleted in
# Keychain Access once no Hoarder-era build is left. Switching identity
# costs a one-time re-grant of Accessibility for Pluck and, for Secrets
# the old build saved, one "allow" Keychain prompt each when first read.

PLUCK_DEFAULT_CERT="pluck-codesign"
KLUG_DEFAULT_CERT="klugutils-codesign"

_cs_info() { printf '\033[36m▸\033[0m %s\n' "$*"; }
_cs_ok()   { printf '\033[32m✓\033[0m %s\n' "$*"; }
_cs_warn() { printf '\033[33m⚠\033[0m %s\n' "$*" >&2; }

# True if a code-signing identity named $1 is usable from the login keychain.
codesign_identity_exists() {
    security find-identity -p codesigning -v 2>/dev/null | grep -q "\"$1\""
}

# Create a self-signed code-signing certificate named $1 and trust it for
# code signing in the user domain (one Touch ID / password prompt).
create_codesign_cert() {
    local cert="$1"
    _cs_info "creating '$cert' self-signed code-signing cert (one-time)…"
    _cs_info "macOS may ask for your password to mark it as trusted."

    # The macOS-bundled LibreSSL produces a PKCS#12 that `security import`
    # accepts; Homebrew OpenSSL 3.x defaults don't without pinning algorithms.
    local ossl="openssl"
    if [[ -x /usr/bin/openssl ]]; then ossl="/usr/bin/openssl"; fi

    local tmpdir
    tmpdir="$(mktemp -d)"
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
        _cs_warn "openssl req failed — cert NOT created"
        rm -rf "$tmpdir"; return 1
    fi

    # An empty PKCS#12 password trips a long-standing "MAC verification
    # failed" bug in `security import`; use a fixed local-only one. The
    # bundle is deleted right after import.
    local p12_pass="pluck-codesign-installer"
    if ! "$ossl" pkcs12 -export \
            -inkey "$tmpdir/key.pem" -in "$tmpdir/cert.pem" \
            -out "$tmpdir/bundle.p12" \
            -password "pass:$p12_pass" -name "$cert" >/dev/null 2>&1; then
        _cs_warn "openssl pkcs12 failed — cert NOT created"
        rm -rf "$tmpdir"; return 1
    fi

    local login_kc="$HOME/Library/Keychains/login.keychain-db"
    # Only codesign may use the private key (-T /usr/bin/codesign; no -A,
    # no -T /usr/bin/security): the Keychain item holding Pluck's data key
    # trusts binaries signed by this identity, so no other app may sign
    # with it. codesign may ask once per build; "Always Allow" covers it.
    if ! security import "$tmpdir/bundle.p12" \
            -k "$login_kc" -P "$p12_pass" \
            -T /usr/bin/codesign >/dev/null 2>&1; then
        _cs_warn "security import failed — cert NOT created"
        rm -rf "$tmpdir"; return 1
    fi

    # Without trust, `find-identity -p codesigning -v` won't list it and
    # codesign refuses to sign with it. User-domain trust needs no sudo but
    # does prompt once.
    security add-trusted-cert -r trustRoot -p codeSign \
        -k "$login_kc" "$tmpdir/cert.pem" >/dev/null 2>&1 \
        || _cs_warn "trust setup didn't complete (re-run the installer to retry)"

    rm -rf "$tmpdir"

    if codesign_identity_exists "$cert"; then
        _cs_ok "created '$cert' in your login keychain"
        return 0
    fi
    _cs_warn "cert imported but not visible as a code-signing identity"
    return 1
}

# Print the identity to sign with, creating the default one if needed.
# Prints nothing (and returns 1) when signing should be skipped.
resolve_codesign_identity() {
    if [[ "$(uname -s)" != "Darwin" ]]; then return 1; fi
    if [[ "${PLUCK_SKIP_CODESIGN:-0}" == "1" ]]; then
        _cs_info "PLUCK_SKIP_CODESIGN=1 — not signing"
        return 1
    fi
    if [[ "${KLUG_SCRATCH:-}" == "1" ]]; then
        _cs_info "KLUG_SCRATCH=1 — ad-hoc signing, no certificate" >&2
        return 1
    fi
    local cert
    if [[ -n "${PLUCK_CODESIGN_CERT:-}" ]]; then
        cert="$PLUCK_CODESIGN_CERT"
    elif [[ -n "${SIGN_IDENTITY:-}" ]]; then
        cert="$SIGN_IDENTITY"
    elif codesign_identity_exists "$KLUG_DEFAULT_CERT"; then
        cert="$KLUG_DEFAULT_CERT"
    else
        cert="$PLUCK_DEFAULT_CERT"
    fi
    if ! codesign_identity_exists "$cert"; then
        if [[ "$cert" == "$PLUCK_DEFAULT_CERT" ]]; then
            create_codesign_cert "$cert" >&2 || return 1
        else
            # The user named a cert explicitly; don't surprise them by
            # creating one under that name.
            _cs_info "no '$cert' code-signing identity in your login keychain — not signing"
            return 1
        fi
    fi
    printf '%s\n' "$cert"
}

# Sign $1 (a binary or a .app) with the resolved identity. Returns 0 on a
# successful stable-identity signature, 1 if signing was skipped or failed
# (the caller decides whether to fall back to ad-hoc).
sign_for_tcc() {
    local target="$1"
    local cert
    cert="$(resolve_codesign_identity)" || return 1
    if codesign --force --deep --sign "$cert" "$target" 2>/dev/null; then
        # Whether macOS still grants Accessibility is measured, not
        # promised: klug checks it after its installers (`klug privacy
        # status`), and `pluck status` says it.
        if [[ -n "${KLUG:-}" ]]; then
            _cs_ok "signed $(basename "$target") with '$cert'"
        else
            _cs_ok "signed $(basename "$target") with '$cert' (\`pluck status\` says whether Accessibility is granted; klug grants the Keychain, else it asks once per build)"
        fi
        # klug's Keychain grant (klugutils docs/plans/klug-one-password.md): in a
        # klug run, adds this build to the product's Keychain items so macOS
        # doesn't ask for them; a no-op (`:`) otherwise. Never fails the install.
        # To stderr: install.sh drops bundle-app.sh's stdout.
        "${KLUG_GRANT:-:}" "$target" >&2 || true
        return 0
    fi
    _cs_warn "codesign failed for $target"
    return 1
}
