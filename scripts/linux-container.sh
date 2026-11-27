#!/usr/bin/env bash
# linux-container.sh: build and test klugutils on a Linux desktop (megabox)
# without touching it. Everything runs in a capped, offline, rootless podman
# container that sees only a scratch checkout; the owner's home, X display,
# session bus and keyring stay out of reach. Two halves:
#
#   On the Mac (it has the network):
#     scripts/linux-container.sh pack OUT_DIR
#       OUT_DIR/src.tar      this checkout's files as they are in the working
#                            tree (tracked + new, not ignored; *.jpg left out)
#       OUT_DIR/vendor.tar   `cargo vendor` of every product workspace and
#                            tools/klug, one directory (--versioned-dirs,
#                            --locked)
#       OUT_DIR/ort.tgz      the ONNX Runtime build ort-sys downloads at build
#                            time (Kludge's bundled embedder), hash-checked
#       OUT_DIR/MANIFEST     the commit, the diff against it, the hashes
#     (macOS tar: no xattrs, no AppleDouble files.) Ship and unpack:
#       ssh megabox 'mkdir -p ~/scratch/X/src ~/scratch/X/cache'
#       ssh megabox 'tar -C ~/scratch/X -xf -' < OUT_DIR/vendor.tar
#       ssh megabox 'tar -C ~/scratch/X/src -xf -' < OUT_DIR/src.tar
#       ssh megabox 'cat > ~/scratch/X/cache/ort.tgz' < OUT_DIR/ort.tgz
#
#   On the Linux host:
#     scripts/linux-container.sh run [--image IMG] [--vendor DIR] [--cache DIR]
#                                    [--ro DIR]... CHECKOUT -- COMMAND [ARG...]
#       Runs COMMAND with CHECKOUT as /work (its working directory), DIR from
#       --vendor at /vendor (read-only), --cache at /cache, each --ro DIR at
#       /ro/<basename> (read-only). CARGO_HOME is /cache/cargo-home, set up
#       in the container to replace crates.io with /vendor (no tracked file
#       is edited), and offline.
#     scripts/linux-container.sh status    what of ours runs, nothing else
#     The hostile rehearsal, from ~/scratch/X (Ermine's CEF from a cache):
#       src/scripts/linux-container.sh run --vendor vendor --cache cache \
#           --ro ~/scratch/kw-klug-cache/cef src -- \
#           bash scripts/rehearse-hostile-linux.sh --log-dir /cache/run1
#
# Baked in, not options: rootless podman only; --cpus 6 --memory 12g
# --memory-swap 12g --pids-limit 2000 --network none --init, its own pid,
# ipc and uts namespaces, --userns keep-id (the commands run as the
# owner's uid, not root: files in the checkout stay theirs, and Chromium
# refuses root), HOME=/tmp/home inside, a 4 h --timeout; nothing of the host is mounted
# but the directories above, and each must be under ~/scratch/ (never ~
# itself, ~/.config, ~/.local, the X socket or the runtime dir); DISPLAY,
# DBUS_SESSION_BUS_ADDRESS and XDG_RUNTIME_DIR never cross. One of our
# containers at a time (label klugutils.capped=1); ^C removes it
# (`podman rm -f`), nothing else is signalled. The image defaults to
# localhost/ermine-fix-env:2 (Arch: rust, Xvfb, dwm, dbus, gnome-keyring)
# and is never pulled.
set -euo pipefail

IMAGE_DEFAULT=localhost/ermine-fix-env:2
LIMITS=(--cpus 6 --memory 12g --memory-swap 12g --pids-limit 2000 --network none)
LABEL=klugutils.capped=1

die() {
    echo "linux-container: $*" >&2
    exit 2
}

pack() {
    local out=${1:-}
    [[ -n $out ]] || die "usage: $0 pack OUT_DIR"
    local wt
    wt=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)
    mkdir -p "$out"
    out=$(cd "$out" && pwd -P)
    cd "$wt"
    echo "== source: the working tree of $wt"
    git ls-files -co --exclude-standard -z |
        grep -zv '\.jpg$' |
        COPYFILE_DISABLE=1 tar --no-xattrs --no-mac-metadata --null -T - -cf "$out/src.tar"
    echo "== vendor: every product workspace and tools/klug (cargo vendor --locked)"
    local p args=() first=""
    for p in ply tatami kludge issei ermine yoink pluck; do
        if [[ -z $first ]]; then first=products/$p/Cargo.toml; else args+=(-s "products/$p/Cargo.toml"); fi
    done
    # klug itself (./klug builds it), which the migrate rehearsal runs.
    args+=(-s tools/klug/Cargo.toml)
    rm -rf "$out/vendor"
    cargo vendor --quiet --versioned-dirs --locked --manifest-path "$first" "${args[@]}" "$out/vendor" >/dev/null
    COPYFILE_DISABLE=1 tar --no-xattrs --no-mac-metadata -C "$out" -cf "$out/vendor.tar" vendor
    rm -rf "$out/vendor"
    if [[ -n $(git status --porcelain -- '*Cargo.lock') ]]; then
        die "cargo vendor changed a Cargo.lock; nothing should"
    fi
    echo "== ort: ONNX Runtime 1.20.0, static, x86_64-unknown-linux-gnu (ort-sys 2.0.0-rc.9's dist.txt)"
    local url=https://parcel.pyke.io/v2/delivery/ortrs/packages/msort-binary/1.20.0/ortrs_static-v1.20.0-x86_64-unknown-linux-gnu.tgz
    local sha=f88a8c1e4b4813a1cfa79af3f35b23addf2f0f36e66c5cd7c88103cb9b30509d
    [[ -f $out/ort.tgz ]] || curl -sSfL -o "$out/ort.tgz" "$url"
    [[ $(shasum -a 256 "$out/ort.tgz" | cut -d' ' -f1) == "$sha" ]] || die "ort.tgz: wrong sha256"
    {
        echo "commit $(git rev-parse HEAD)"
        echo "packed $(date -u +%FT%TZ)"
        echo "--- changes against the commit (git status --short; *.jpg left out)"
        git status --short | grep -v '\.jpg$' || true
    } >"$out/MANIFEST"
    # The checkout carries it too (it has no .git): .klug-pack-manifest.
    COPYFILE_DISABLE=1 tar --no-xattrs --no-mac-metadata -rf "$out/src.tar" \
        -s ',^MANIFEST$,.klug-pack-manifest,' -C "$out" MANIFEST
    {
        echo "--- sha256"
        (cd "$out" && shasum -a 256 src.tar vendor.tar ort.tgz)
    } >>"$out/MANIFEST"
    cat "$out/MANIFEST"
}

# A host directory we may mount: an existing directory strictly under
# ~/scratch/, and nothing a desktop session lives in.
mountable() {
    local d=$1 real home scratch
    [[ -d $d ]] || die "$d is not a directory"
    real=$(realpath -e "$d")
    home=$(realpath -e "$HOME")
    scratch="$home/scratch"
    [[ $real == *[:,]* ]] && die "$real: a ':' or ',' in a mount path"
    [[ $real == "$scratch"/?* ]] || die "$real is not under $scratch/: refusing to mount it"
    case "$real" in
    "$home" | "$home/.config"* | "$home/.local"* | "$home/.ply"* | "$home/.cache"* | /tmp/.X11-unix* | /run/user*)
        die "refusing to mount $real"
        ;;
    esac
    printf '%s' "$real"
}

ours_running() {
    podman ps --filter "label=$LABEL" --format '{{.Names}}'
}

run() {
    local image=$IMAGE_DEFAULT vendor="" cache="" ro=() checkout=""
    while (($#)); do
        case "$1" in
        --image) image=${2:?}; shift 2 ;;
        --vendor) vendor=${2:?}; shift 2 ;;
        --cache) cache=${2:?}; shift 2 ;;
        --ro) ro+=("${2:?}"); shift 2 ;;
        --) shift; break ;;
        -*) die "unknown option $1" ;;
        *) [[ -z $checkout ]] || die "one checkout only"; checkout=$1; shift ;;
        esac
    done
    [[ -n $checkout && $# -gt 0 ]] || die "usage: $0 run [options] CHECKOUT -- COMMAND [ARG...]"
    [[ $(uname -s) == Linux ]] || die "run is for the Linux host"
    command -v podman >/dev/null || die "no podman"
    [[ $(id -u) != 0 ]] || die "not as root: rootless podman only"
    [[ $(podman info --format '{{.Host.Security.Rootless}}' 2>/dev/null) == true ]] ||
        die "podman is not rootless here"
    podman image exists "$image" || die "no image $image (it is never pulled)"
    local running
    running=$(ours_running)
    [[ -z $running ]] || die "one of ours already runs ($running); one container at a time"

    local mounts=() real
    real=$(mountable "$checkout")
    mounts+=(-v "$real:/work:rw")
    if [[ -n $vendor ]]; then real=$(mountable "$vendor"); mounts+=(-v "$real:/vendor:ro"); fi
    if [[ -n $cache ]]; then real=$(mountable "$cache"); mounts+=(-v "$real:/cache:rw"); fi
    local d
    for d in "${ro[@]}"; do
        real=$(mountable "$d")
        mounts+=(-v "$real:/ro/$(basename "$real"):ro")
    done

    local cargo_home=/tmp/home/.cargo
    [[ -n $cache ]] && cargo_home=/cache/cargo-home
    local name
    name=klug-capped-$(date +%Y%m%d-%H%M%S)
    trap 'podman rm -f "$name" >/dev/null 2>&1 || true; exit 130' INT TERM HUP
    echo "linux-container: $name on $image: ${LIMITS[*]}; mounts: ${mounts[*]}" >&2
    # The prologue runs in the container: no host session reaches it, and
    # cargo reads crates from /vendor through CARGO_HOME's config only.
    local prologue
    prologue='set -e
mkdir -p "$HOME" /tmp/.X11-unix 2>/dev/null || true
chmod 1777 /tmp/.X11-unix 2>/dev/null || true
for v in DISPLAY DBUS_SESSION_BUS_ADDRESS XDG_RUNTIME_DIR WAYLAND_DISPLAY; do
    if [ -n "$(printenv "$v")" ]; then echo "linux-container: $v is set in the container" >&2; exit 2; fi
done
if [ -d /vendor ]; then
    mkdir -p "$CARGO_HOME"
    printf "[source.crates-io]\nreplace-with = \"vendored\"\n\n[source.vendored]\ndirectory = \"/vendor\"\n\n[net]\noffline = true\n" >"$CARGO_HOME/config.toml"
fi
exec "$@"'
    local rc=0
    podman run --rm --name "$name" --label "$LABEL" --init \
        "${LIMITS[@]}" --timeout 14400 --stop-timeout 5 \
        --pid private --ipc private --uts private \
        --userns keep-id --tz UTC \
        -e HOME=/tmp/home -e USER=tester \
        -e CARGO_HOME="$cargo_home" -e CARGO_NET_OFFLINE=true \
        -e TERM=dumb -e LANG=C.UTF-8 \
        -w /work "${mounts[@]}" \
        "$image" bash -c "$prologue" capped "$@" || rc=$?
    trap - INT TERM HUP
    return $rc
}

case "${1:-}" in
pack) shift; pack "$@" ;;
run) shift; run "$@" ;;
status) ours_running ;;
*) die "usage: $0 pack OUT_DIR | run [options] CHECKOUT -- COMMAND [ARG...] | status" ;;
esac
