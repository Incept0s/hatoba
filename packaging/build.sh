#!/bin/sh
# Build the Linux packages of Hatoba: rpm, deb, Arch package, AppImage
# and a tarball.
#
#   packaging/build.sh [rpm] [deb] [arch] [appimage] [tar]      (default: all)
#
# Environment:
#   BIN=path        use this release binary instead of building one
#   COMPAT=0        build on the host (cargo build --release) instead of in
#                   the old-glibc container (packaging/build-in-container.sh)
#   OUT=dir         where the packages go (default: rust/dist)
set -eu
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/.." && pwd)
src=$root/upstream
out=${OUT:-$root/dist}
version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$root/Cargo.toml" | head -1)
release=${RELEASE:-1}
machine=$(uname -m)
case "$machine" in
    x86_64) deb_arch=amd64 ;;
    aarch64) deb_arch=arm64 ;;
    *) deb_arch=$machine ;;
esac
[ $# -gt 0 ] || set -- rpm deb arch appimage tar
say() { printf '\n== %s\n' "$*"; }
# Remove a scratch directory below $out; refuses anything else.
scrub() {
    case "$1" in
        "${out:?}"/?*) rm -rf -- "$1" ;;
        *) echo "refusing to remove $1" >&2; exit 1 ;;
    esac
}

# ---------------------------------------------------------------- binary
if [ -z "${BIN:-}" ]; then
    if [ "${COMPAT:-1}" = 1 ] && { command -v podman || command -v docker; } >/dev/null 2>&1; then
        say "building in the compatibility container"
        "$here/build-in-container.sh"
        BIN=$root/target-compat/release/hatoba
    else
        say "building on the host (the packages need this host's glibc or newer)"
        (cd "$root" && cargo build --release --locked)
        BIN=$root/target/release/hatoba
    fi
fi
[ -x "$BIN" ] || { echo "no binary at $BIN" >&2; exit 1; }
glibc=$(objdump -T "$BIN" 2>/dev/null | sed -n 's/.*GLIBC_\([0-9.]*\).*/\1/p' | sort -V | tail -1)
say "binary: $BIN (needs glibc >= ${glibc:-?})"

# ---------------------------------------------------------- staging tree
mkdir -p "$out"
stage=$out/stage
scrub "$stage"
mkdir -p "$stage/usr/bin" "$stage/usr/share/hatoba" "$stage/usr/share/applications" \
    "$stage/usr/share/metainfo" "$stage/usr/share/doc/hatoba" "$stage/usr/share/licenses/hatoba"
install -m 755 "$BIN" "$stage/usr/bin/hatoba"
# the helper programs of the Windows distribution are modes of the binary
# (a link named ttpmacro or ttpmenu works too; not shipped, so Hatoba installs
# next to other Tera Term ports)
for tool in macro menu keycode; do ln -s hatoba "$stage/usr/bin/hatoba-$tool"; done

share=$stage/usr/share/hatoba
rel=$src/installer/release
mkdir -p "$share/lang" "$share/help" "$share/macro" "$share/keyboard"
cp "$rel"/lang_utf8/*.lng "$share/lang/"
cp -r "$rel/theme" "$share/theme"
cp "$rel"/*.ttl "$share/macro/"
cp "$rel"/*.CNF "$share/keyboard/"
cp "$rel/TERATERM.INI" "$share/TERATERM.INI.sample"
if [ -f "$rel/TSPECIAL1.TTF" ]; then cp "$rel/TSPECIAL1.TTF" "$share/"; fi
for lang in en ja; do
    if [ -d "$src/doc/$lang/html" ]; then cp -r "$src/doc/$lang/html" "$share/help/$lang"; fi
done
find "$share" -type f \( -name 'CMakeLists.txt' -o -name '*.pl' -o -name '*.hhc' -o -name '*.hhk' -o -name '*.hhp' \) -delete
find "$share" -type f -exec chmod 644 {} +
find "$share" -type d -exec chmod 755 {} +

install -m 644 "$here/hatoba.desktop" "$stage/usr/share/applications/hatoba.desktop"
sed -e "s/@VERSION@/$version/" -e "s/@DATE@/$(date -u +%Y-%m-%d)/" \
    "$here/io.github.incept0s.hatoba.metainfo.xml" \
    > "$stage/usr/share/metainfo/io.github.incept0s.hatoba.metainfo.xml"
icon=$root/assets/icons/hatoba.png
for size in 16 24 32 48 64 128 256; do
    d=$stage/usr/share/icons/hicolor/${size}x${size}/apps
    mkdir -p "$d"
    if command -v magick >/dev/null 2>&1; then magick "$icon" -resize ${size}x${size} "$d/hatoba.png"
    elif command -v convert >/dev/null 2>&1; then convert "$icon" -resize ${size}x${size} "$d/hatoba.png"
    else cp "$icon" "$d/hatoba.png"; fi
done
install -m 644 "$root/README.md" "$stage/usr/share/doc/hatoba/README.md"
install -m 644 "$root/LICENSE" "$stage/usr/share/licenses/hatoba/LICENSE"
install -m 644 "$root/THIRD-PARTY.md" "$stage/usr/share/doc/hatoba/THIRD-PARTY.md"
python3 "$here/third-party-licenses.py" "$stage/usr/share/licenses/hatoba/THIRD-PARTY-LICENSES.txt"
if command -v desktop-file-validate >/dev/null 2>&1; then
    desktop-file-validate "$stage/usr/share/applications/hatoba.desktop"
fi

summary="Terminal for serial ports, Telnet and SSH (Rust port of Tera Term)"
description="Hatoba is a terminal emulator (VT100-VT525, TEK4010) for serial ports,
Telnet, SSH, local shells and Unix sockets, with XMODEM/YMODEM/ZMODEM/Kermit/
B-Plus/Quick-VAN file transfer, SCP, logging and the TTL macro language.
It is a Rust port of Tera Term and uses the same TERATERM.INI, KEYBOARD.CNF,
language files and macros as Tera Term for Windows. Not affiliated with or
endorsed by the TeraTerm Project."

# ------------------------------------------------------------------- tar
build_tar() {
    say "tar.gz (portable: unpack anywhere, run bin/hatoba)"
    name=hatoba-$version-linux-$machine
    scrub "$out/$name"
    mkdir -p "$out/$name"
    cp -a "$stage/usr/." "$out/$name/"
    tar -C "$out" --owner=0 --group=0 -czf "$out/$name.tar.gz" "$name"
    scrub "$out/$name"
    echo "$out/$name.tar.gz"
}

# ------------------------------------------------------------------- rpm
build_rpm() {
    if ! command -v rpmbuild >/dev/null 2>&1; then
        echo "rpmbuild not found, skipping rpm"
        return 0
    fi
    say "rpm"
    top=$out/rpmbuild
    scrub "$top"
    mkdir -p "$top/SPECS"
    cat > "$top/SPECS/hatoba.spec" <<SPEC
Name:           hatoba
Version:        $version
Release:        $release
Summary:        $summary
License:        BSD-3-Clause
URL:            https://github.com/Incept0s/hatoba
AutoReqProv:    yes
# the graphics and input libraries are loaded at run time
Requires:       (libGL.so.1()(64bit) or libEGL.so.1()(64bit))
Requires:       libxkbcommon.so.0()(64bit)
Recommends:     libwayland-client.so.0()(64bit)
Recommends:     libX11.so.6()(64bit)
Recommends:     libXcursor.so.1()(64bit)
Recommends:     libXi.so.6()(64bit)
Recommends:     xdg-desktop-portal
Recommends:     fontconfig
Suggests:       cups-client
Suggests:       lrzsz

%description
$description

%install
mkdir -p %{buildroot}
cp -a $stage/usr %{buildroot}/

%files
%license /usr/share/licenses/hatoba/LICENSE
%license /usr/share/licenses/hatoba/THIRD-PARTY-LICENSES.txt
%doc /usr/share/doc/hatoba/README.md
%doc /usr/share/doc/hatoba/THIRD-PARTY.md
/usr/bin/hatoba
/usr/bin/hatoba-macro
/usr/bin/hatoba-menu
/usr/bin/hatoba-keycode
/usr/share/hatoba
/usr/share/applications/hatoba.desktop
/usr/share/metainfo/io.github.incept0s.hatoba.metainfo.xml
/usr/share/icons/hicolor/*/apps/hatoba.png
SPEC
    rpmbuild -bb --nodeps --quiet \
        --define "_topdir $top" --define "_build_id_links none" --define "debug_package %{nil}" \
        --define "__strip /bin/true" --define "__brp_strip %{nil}" \
        "$top/SPECS/hatoba.spec"
    find "$top/RPMS" -name '*.rpm' -exec mv {} "$out/" \;
    scrub "$top"
    ls "$out"/hatoba-"$version"-*.rpm
}

# ------------------------------------------------------------------- deb
build_deb() {
    say "deb"
    work=$out/deb
    scrub "$work"
    mkdir -p "$work/control" "$work/data"
    cp -a "$stage/usr" "$work/data/"
    # Debian keeps licences in /usr/share/doc/<package>/copyright
    cat "$work/data/usr/share/licenses/hatoba/LICENSE" "$work/data/usr/share/licenses/hatoba/THIRD-PARTY-LICENSES.txt" \
        > "$work/data/usr/share/doc/hatoba/copyright"
    rm -r -- "$work/data/usr/share/licenses"
    size=$(du -sk "$work/data/usr" | cut -f1)
    cat > "$work/control/control" <<CTL
Package: hatoba
Version: $version-$release
Architecture: $deb_arch
Maintainer: Incept0s <Incept0s@users.noreply.github.com>
Installed-Size: $size
Depends: libc6 (>= ${glibc:-2.28}), libgcc-s1 | libgcc1
Recommends: libgl1 | libegl1, libxkbcommon0, libwayland-client0, libx11-6, libxcursor1, libxi6, libxkbcommon-x11-0, xdg-desktop-portal, fontconfig
Suggests: cups-client, lrzsz
Section: comm
Priority: optional
Homepage: https://github.com/Incept0s/hatoba
Description: $summary
$(printf '%s\n' "$description" | sed 's/^/ /')
CTL
    (cd "$work/data" && find usr -type f -exec md5sum {} + | sort -k2) > "$work/control/md5sums"
    tar_opts="--owner=0 --group=0 --numeric-owner --sort=name"
    (cd "$work/control" && tar $tar_opts -cJf ../control.tar.xz ./control ./md5sums)
    (cd "$work/data" && tar $tar_opts -cJf ../data.tar.xz ./usr)
    printf '2.0\n' > "$work/debian-binary"
    deb=$out/hatoba_${version}-${release}_${deb_arch}.deb
    rm -f -- "$deb"
    (cd "$work" && ar rc "$deb" debian-binary control.tar.xz data.tar.xz)
    scrub "$work"
    echo "$deb"
}

# ------------------------------------------------------------------ Arch
# A pacman package (.pkg.tar.zst), put together by hand like the deb so that
# no Arch tools are needed: .PKGINFO plus the files, owned by root.
build_arch() {
    if ! command -v zstd >/dev/null 2>&1; then
        echo "zstd not found, skipping the Arch package"
        return 0
    fi
    say "Arch Linux package"
    work=$out/arch
    scrub "$work"
    mkdir -p "$work"
    cp -a "$stage/usr" "$work/"
    size=$(du -sb "$work/usr" | cut -f1)
    cat > "$work/.PKGINFO" <<INFO
# Generated by packaging/build.sh
pkgname = hatoba
pkgbase = hatoba
xdata = pkgtype=pkg
pkgver = $version-$release
pkgdesc = $summary
url = https://github.com/Incept0s/hatoba
builddate = $(date -u +%s)
packager = Incept0s <Incept0s@users.noreply.github.com>
size = $size
arch = $machine
license = BSD-3-Clause
depend = glibc
depend = gcc-libs
depend = libxkbcommon
depend = libglvnd
optdepend = wayland: Wayland sessions
optdepend = libx11: X11 sessions
optdepend = libxcursor: mouse cursors on X11
optdepend = libxi: input on X11
optdepend = libxkbcommon-x11: keyboard on X11
optdepend = mesa: OpenGL drivers
optdepend = xdg-desktop-portal: file dialogs
optdepend = fontconfig: default font lookup
optdepend = cups: printing
optdepend = lrzsz: rz/sz on the local side
INFO
    files=".PKGINFO"
    # the file list pacman uses for integrity checks, where bsdtar is there
    if command -v bsdtar >/dev/null 2>&1; then
        (cd "$work" && LANG=C bsdtar -czf .MTREE --format=mtree \
            --options='!all,use-set,type,uid,gid,mode,time,size,sha256,link' .PKGINFO usr)
        files=".PKGINFO .MTREE"
    fi
    pkg=$out/hatoba-$version-$release-$machine.pkg.tar.zst
    rm -f -- "$pkg"
    (cd "$work" && tar --owner=0 --group=0 --numeric-owner --sort=name -cf - $files usr | zstd -19 -T0 -q -o "$pkg")
    scrub "$work"
    echo "$pkg"
}

# -------------------------------------------------------------- AppImage
build_appimage() {
    if ! command -v mksquashfs >/dev/null 2>&1; then
        echo "mksquashfs not found, skipping AppImage"
        return 0
    fi
    say "AppImage"
    app=$out/AppDir
    scrub "$app"
    mkdir -p "$app"
    cp -a "$stage/usr" "$app/"
    cp "$here/hatoba.desktop" "$app/hatoba.desktop"
    cp "$stage/usr/share/icons/hicolor/256x256/apps/hatoba.png" "$app/hatoba.png"
    ln -s hatoba.png "$app/.DirIcon"
    cat > "$app/AppRun" <<'RUN'
#!/bin/sh
# Hatoba finds its data in ../share/hatoba next to the binary.
here=$(dirname "$(readlink -f "$0")")
# a link named ttpmacro / ttpmenu / hatoba-keycode selects that tool
case "$(basename "${ARGV0:-hatoba}")" in
    ttpmacro|hatoba-macro) exec "$here/usr/bin/hatoba" --macro "$@" ;;
    ttpmenu|hatoba-menu) exec "$here/usr/bin/hatoba" --menu "$@" ;;
    keycode|hatoba-keycode) exec "$here/usr/bin/hatoba" --keycode "$@" ;;
esac
exec "$here/usr/bin/hatoba" "$@"
RUN
    chmod 755 "$app/AppRun"
    runtime=${APPIMAGE_RUNTIME:-$out/runtime-$machine}
    if [ ! -s "$runtime" ]; then
        url=https://github.com/AppImage/type2-runtime/releases/download/continuous/runtime-$machine
        echo "fetching the AppImage runtime: $url"
        if ! curl -fsSL -o "$runtime" "$url"; then
            echo "cannot download the AppImage runtime; set APPIMAGE_RUNTIME=file" >&2
            rm -f -- "$runtime"
            return 1
        fi
    fi
    sq=$out/hatoba.squashfs
    rm -f -- "$sq"
    mksquashfs "$app" "$sq" -root-owned -noappend -quiet -no-progress -comp zstd -Xcompression-level 19 -b 1M >/dev/null
    img=$out/Hatoba-$version-$machine.AppImage
    # written beside and renamed: replacing works while an old copy runs
    cat "$runtime" "$sq" > "$img.new"
    chmod 755 "$img.new"
    mv -f -- "$img.new" "$img"
    rm -f -- "$sq"
    scrub "$app"
    echo "$img"
}

for what in "$@"; do
    case "$what" in
        rpm) build_rpm ;;
        deb) build_deb ;;
        arch) build_arch ;;
        appimage) build_appimage ;;
        tar) build_tar ;;
        *) echo "unknown package type: $what" >&2; exit 2 ;;
    esac
done
scrub "$stage"
say "done"
ls -la "$out"
