#!/bin/sh
# Build the release binary inside an old distribution so that it runs on
# every current one (glibc 2.28: RHEL 8, Debian 10, Ubuntu 18.10 and newer).
# The host's Rust toolchain is reused; only a C compiler is installed.
#
#   packaging/build-in-container.sh            -> target-compat/release/hatoba
set -eu
# the sources embed files from upstream/installer
repo=$(cd "$(dirname "$0")/.." && pwd)
engine=${CONTAINER_ENGINE:-$(command -v podman || command -v docker)}
image=${COMPAT_IMAGE:-docker.io/library/almalinux:8}
rustup_home=${RUSTUP_HOME:-$HOME/.rustup}
cargo_home=${CARGO_HOME:-$HOME/.cargo}
# label=disable: do not relabel the home directories on SELinux hosts
exec "$engine" run --rm --security-opt label=disable \
    -v "$repo":/src -v "$rustup_home":/rustup:ro -v "$cargo_home":/cargo \
    -e RUSTUP_HOME=/rustup -e CARGO_HOME=/cargo -e CARGO_TARGET_DIR=/src/target-compat \
    -w /src "$image" sh -c '
        set -e
        (command -v gcc >/dev/null) || {
            if command -v dnf >/dev/null; then dnf -y -q install gcc make >/dev/null
            else apt-get update -qq && apt-get install -y -qq gcc make >/dev/null; fi
        }
        export PATH=/cargo/bin:$PATH
        cargo build --release --locked
        ldd --version | head -1
    '
