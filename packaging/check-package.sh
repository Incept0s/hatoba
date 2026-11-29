#!/bin/sh
# Smoke test of a package inside a fresh distribution container.
# Called by packaging/check.sh as:  check-package.sh <file in /d>
# Installs the package, then checks that the program starts and finds its data.
set -eu
pkg=$1
case "$pkg" in
    *.rpm) rpm -i --nodeps "$pkg" ;;
    *.deb) dpkg -i --force-depends "$pkg" >/dev/null ;;
    *.pkg.tar.zst)
        # with the dependencies, as a user would install it
        pacman -Sy --noconfirm >/dev/null
        pacman -U --noconfirm "$pkg" >/dev/null
        pacman -Qi hatoba | head -4
        ;;
    *) echo "unknown package type: $pkg" >&2; exit 2 ;;
esac
hatoba --version
test -x /usr/bin/hatoba-macro
test -f /usr/share/licenses/hatoba/LICENSE || test -f /usr/share/doc/hatoba/copyright
test -f /usr/share/hatoba/lang/ja_JP.lng
test -f /usr/share/hatoba/help/en/index.html
test -f /usr/share/hatoba/theme/color/Dracula.ini
test -f /usr/share/applications/hatoba.desktop
test -f /usr/share/icons/hicolor/48x48/apps/hatoba.png
hatoba --help | head -3
echo "glibc: $(ldd --version | head -1)"
echo "PACKAGE OK: $pkg"
