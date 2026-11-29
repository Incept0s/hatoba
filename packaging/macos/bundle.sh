#!/bin/sh
# Build "Hatoba.app" and a .dmg on macOS.  Run on a Mac:
#
#   packaging/macos/bundle.sh [universal]
#
# "universal" builds for Apple silicon and Intel and joins them with lipo
# (needs both rustup targets).  The bundle is ad-hoc signed; for
# distribution sign and notarize it with your Developer ID.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
src=$root/upstream
out=${OUT:-$root/dist}
version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$root/Cargo.toml" | head -1)
export MACOSX_DEPLOYMENT_TARGET=11.0
cd "$root"
if [ "${1:-}" = universal ]; then
    cargo build --release --locked --target aarch64-apple-darwin
    cargo build --release --locked --target x86_64-apple-darwin
    mkdir -p target/universal
    lipo -create -output target/universal/hatoba \
        target/aarch64-apple-darwin/release/hatoba target/x86_64-apple-darwin/release/hatoba
    bin=target/universal/hatoba
    arch=universal
else
    cargo build --release --locked
    bin=target/release/hatoba
    arch=$(uname -m)
fi

mkdir -p "$out"
app="$out/Hatoba.app"
case "$app" in "${out:?}"/?*) rm -rf -- "$app" ;; esac
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources/share/hatoba"
install -m 755 "$bin" "$app/Contents/MacOS/hatoba"
for tool in ttpmacro ttpmenu hatoba-keycode; do ln -s hatoba "$app/Contents/MacOS/$tool"; done
sed "s/@VERSION@/$version/g" "$here/Info.plist.in" > "$app/Contents/Info.plist"

# data: the binary looks in ../Resources/share/hatoba and ../share/hatoba
share="$app/Contents/Resources/share/hatoba"
rel=$src/installer/release
mkdir -p "$share/lang" "$share/help" "$share/macro" "$share/keyboard"
cp "$rel"/lang_utf8/*.lng "$share/lang/"
cp -R "$rel/theme" "$share/theme"
cp "$rel"/*.ttl "$share/macro/"
cp "$rel"/*.CNF "$share/keyboard/"
cp "$rel/TERATERM.INI" "$share/TERATERM.INI.sample"
for lang in en ja; do
    if [ -d "$src/doc/$lang/html" ]; then cp -R "$src/doc/$lang/html" "$share/help/$lang"; fi
done
cp "$root/LICENSE" "$root/THIRD-PARTY.md" "$app/Contents/Resources/"
python3 "$here/../third-party-licenses.py" "$app/Contents/Resources/THIRD-PARTY-LICENSES.txt"

# icon
set=$out/hatoba.iconset
mkdir -p "$set"
for s in 16 32 128 256 512; do
    sips -z $s $s "$root/assets/icons/hatoba.png" --out "$set/icon_${s}x${s}.png" >/dev/null
    d=$((s * 2))
    sips -z $d $d "$root/assets/icons/hatoba.png" --out "$set/icon_${s}x${s}@2x.png" >/dev/null
done
iconutil -c icns "$set" -o "$app/Contents/Resources/hatoba.icns"
case "$set" in "${out:?}"/?*) rm -rf -- "$set" ;; esac

codesign --force --deep --sign - "$app"
dmg="$out/Hatoba-$version-macos-$arch.dmg"
rm -f -- "$dmg"
hdiutil create -volname "Hatoba" -srcfolder "$app" -ov -format UDZO "$dmg" >/dev/null
echo "$dmg"
