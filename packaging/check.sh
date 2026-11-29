#!/bin/sh
# Install the built packages in clean containers of several distributions
# and check that the program starts there.
#
#   packaging/check.sh            (after packaging/build.sh)
set -eu
here=$(cd "$(dirname "$0")" && pwd)
dist=${OUT:-$here/../dist}
dist=$(cd "$dist" && pwd)
engine=${CONTAINER_ENGINE:-$(command -v podman || command -v docker)}
# only what was built is checked
first() {
    for f in "$@"; do
        if [ -e "$f" ]; then basename "$f"; return 0; fi
    done
    return 0
}
rpm=$(first "$dist"/hatoba-*.rpm)
deb=$(first "$dist"/hatoba_*.deb)
arch=$(first "$dist"/hatoba-*.pkg.tar.zst)
status=0
check() {
    image=$1
    file=$2
    printf '\n== %s: %s\n' "$image" "$file"
    if ! "$engine" run --rm --security-opt label=disable \
        -v "$dist":/d:ro -v "$here/check-package.sh":/check-package.sh:ro \
        "$image" /bin/sh /check-package.sh "/d/$file"; then
        echo "FAILED on $image"
        status=1
    fi
}
if [ -n "$rpm" ]; then
    for image in ${RPM_IMAGES:-docker.io/library/almalinux:8 registry.fedoraproject.org/fedora:44}; do
        check "$image" "$rpm"
    done
fi
if [ -n "$deb" ]; then
    for image in ${DEB_IMAGES:-docker.io/library/debian:12 docker.io/library/ubuntu:22.04 docker.io/library/ubuntu:24.04}; do
        check "$image" "$deb"
    done
fi
if [ -n "$arch" ]; then
    for image in ${ARCH_IMAGES:-docker.io/library/archlinux:latest}; do
        check "$image" "$arch"
    done
fi
exit $status
