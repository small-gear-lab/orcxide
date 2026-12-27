#!/bin/sh
# Build orcxide-relay for SSH hosts and put it beside orcxide, under the name orcxide looks for.
#
#   scripts/build-relays.sh [RUST_TARGET...]
#
# Without a target, the one of this machine: statically linked, so that it also runs on hosts with an older C library.
# Another target needs its standard library and a linker for it (CARGO_TARGET_<TARGET>_LINKER).
set -eu

cd "$(dirname "$0")/.."
out=${CARGO_TARGET_DIR:-target}
[ $# -gt 0 ] || set -- "$(rustc -vV | sed -n 's/^host: //p')"

for target in "$@"; do
    case $target in
    x86_64-*linux*) name=linux-x86_64 ;;
    aarch64-*linux*) name=linux-aarch64 ;;
    aarch64-apple-darwin) name=darwin-arm64 ;;
    x86_64-apple-darwin) name=darwin-x86_64 ;;
    *)
        echo "build-relays: no SSH host is known to run $target" >&2
        exit 1
        ;;
    esac
    case $target in
    *linux*) flags="-C target-feature=+crt-static" ;;
    *) flags= ;;
    esac
    RUSTFLAGS="$flags" cargo build --release -p orcxide-daemon --bin orcxide-relay --target "$target"
    mkdir -p "$out/release"
    cp "$out/$target/release/orcxide-relay" "$out/release/orcxide-relay-$name"
    echo "$out/release/orcxide-relay-$name"
done
