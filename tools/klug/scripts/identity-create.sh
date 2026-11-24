#!/usr/bin/env bash
# identity-create.sh <name>: makes the self-signed code-signing identity
# <name> (klugutils-codesign) in the login keychain and trusts it for code
# signing. Run by `klug identity create` (and `klug migrate` / a first
# `klug install` when it is missing); not meant to be run by hand.
#
# The same steps as create_codesign_cert in the products'
# scripts/codesign-lib.sh (products/kludge/scripts/codesign-lib.sh): an
# RSA-2048 certificate valid ten years with codeSigning extended key usage,
# imported so that only /usr/bin/codesign may use its private key, then
# trusted in the user domain (one password prompt). The private key lives
# only in a 0700 temp dir that is removed on every exit, and in the keychain.
# `klug identity create` then adds `codesign:` to the key's partition list
# (src/grant.rs, with the login password typed at the terminal), so codesign
# signs with no dialog; macOS's own trust dialog above can't take a password
# from klug, so a new identity is two password entries, once per Mac.
set -euo pipefail

cert="${1:?usage: identity-create.sh <name>}"
if [[ "$(uname -s)" != "Darwin" ]]; then
    echo "identity-create.sh: macOS only" >&2
    exit 1
fi
if [[ "${KLUG_SCRATCH:-0}" == "1" ]]; then
    echo "identity-create.sh: KLUG_SCRATCH=1: no certificate is made for a scratch run" >&2
    exit 1
fi

info() { printf '> %s\n' "$*"; }
warn() { printf '! %s\n' "$*" >&2; }

if security find-identity -p codesigning -v 2>/dev/null | grep -q "\"$cert\""; then
    info "'$cert' already exists"
    exit 0
fi

info "creating the self-signed code-signing certificate '$cert' (once per Mac)"
info "macOS asks for your password once, to trust it for code signing"

# The macOS-bundled LibreSSL makes a PKCS#12 that `security import`
# accepts; Homebrew OpenSSL 3.x does not without pinning algorithms.
ossl="openssl"
if [[ -x /usr/bin/openssl ]]; then ossl="/usr/bin/openssl"; fi

tmpdir="$(mktemp -d)"
trap 'rm -rf "$tmpdir"' EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
trap 'exit 129' HUP
chmod 700 "$tmpdir"

# keyUsage / extendedKeyUsage must be non-critical, or find-identity flags
# "Invalid Key Usage for policy" and codesign refuses the certificate.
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
    warn "openssl req failed: '$cert' was not created"
    exit 1
fi

# An empty PKCS#12 password trips "MAC verification failed" in `security
# import`; a fixed local-only one is used. The bundle lives only in the
# 0700 temp dir.
p12_pass="klugutils-codesign-installer"
if ! "$ossl" pkcs12 -export \
        -inkey "$tmpdir/key.pem" -in "$tmpdir/cert.pem" \
        -out "$tmpdir/bundle.p12" \
        -password "pass:$p12_pass" -name "$cert" >/dev/null 2>&1; then
    warn "openssl pkcs12 failed: '$cert' was not created"
    exit 1
fi

login_kc="$HOME/Library/Keychains/login.keychain-db"
# Only codesign may use the private key: -T /usr/bin/codesign, and no -A
# and no -T /usr/bin/security. Each store key's Keychain item trusts what
# this identity signs, so no other app may sign with it.
if ! security import "$tmpdir/bundle.p12" \
        -k "$login_kc" -P "$p12_pass" \
        -T /usr/bin/codesign >/dev/null 2>&1; then
    warn "security import failed: '$cert' was not created"
    exit 1
fi

# Without trust, find-identity -v doesn't list it and codesign refuses it.
# User-domain trust needs no sudo but asks for the password once.
security add-trusted-cert -r trustRoot -p codeSign \
    -k "$login_kc" "$tmpdir/cert.pem" >/dev/null 2>&1 \
    || warn "the trust setting didn't complete (run \`klug identity create\` again)"

if security find-identity -p codesigning -v 2>/dev/null | grep -q "\"$cert\""; then
    info "created '$cert' in your login keychain"
    info "klug lets codesign use its key next (your login password, once); if you skip that,"
    info "codesign asks once for access to its key on the first signing: choose Always Allow"
    exit 0
fi
warn "'$cert' was imported but is not a valid code-signing identity"
exit 1
