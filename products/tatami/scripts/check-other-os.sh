#!/bin/sh
# Lint the workspace for the operating system this machine is not: the
# macOS target from Linux, the Linux target from a Mac. tatami has one
# core and two backends, and a change made on one side must still compile
# on the other. This is a type-check only: nothing is linked or run, so
# it does not replace `cargo test` on the other machine.
#
# Needs the other target once: `rustup target add <target>`.
set -eu
cd "$(dirname "$0")/.."

case "$(uname -s)" in
Linux) target=aarch64-apple-darwin ;;
Darwin) target=x86_64-unknown-linux-gnu ;;
*) echo "check-other-os: unsupported host $(uname -s)" >&2; exit 2 ;;
esac

if ! rustup target list --installed | grep -qx "$target"; then
    echo "check-other-os: run \`rustup target add $target\` first" >&2
    exit 2
fi

if [ "$target" = aarch64-apple-darwin ]; then
    # objc2's exception helper compiles one Objective-C file, and Linux
    # has no compiler for it. A check never links, so an empty object in
    # an empty archive is enough to let the build script finish.
    stubs=$(mktemp -d)
    trap 'rm -rf "$stubs"' EXIT
    cat >"$stubs/cc" <<'EOF'
#!/bin/sh
out=
while [ $# -gt 0 ]; do [ "$1" = -o ] && out=$2; shift; done
[ -n "$out" ] && exec cc -c -x c /dev/null -o "$out"
exit 0
EOF
    cat >"$stubs/ar" <<'EOF'
#!/bin/sh
for a in "$@"; do case $a in *.a) printf '!<arch>\n' >"$a"; exit 0 ;; esac; done
exit 0
EOF
    chmod +x "$stubs/cc" "$stubs/ar"
    export CC_aarch64_apple_darwin="$stubs/cc" AR_aarch64_apple_darwin="$stubs/ar"
fi

cargo clippy --workspace --all-targets --features tatami-core/fake --target "$target" -- -D warnings
echo "check-other-os: $target ok"
