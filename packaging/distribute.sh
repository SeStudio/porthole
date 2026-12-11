#!/usr/bin/env bash
# Assemble installers from the individual release archives in PORTHOLE_OUT.
set -euo pipefail
cd "$(dirname "$0")/.."
platform=${1:?expected linux, windows, or macos}
version=${2:?expected version}
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]
edition=${PORTHOLE_EDITION:-standalone}
case "$edition" in
    standalone) default_out=dist ;;
    steam) default_out=dist/steam ;;
    *) echo "Unknown edition: $edition" >&2; exit 2 ;;
esac
out=$(cd "${PORTHOLE_OUT:-$default_out}" && pwd)
prefix="$out/porthole-$version"
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
pack() {
    (cd "$1" && zip -qry "$tmp/new.zip" .)
    mv "$tmp/new.zip" "$prefix-$2.zip"
}
unpack_desktop() {
    local package=$1 dest=$2 bundled="$2/${3:-}addons/bundled" addon
    unzip -q "$package" -d "$dest"
    for addon in "$bundled"/*; do
        [[ -e "$addon" ]] || continue
        if [[ "$edition" != standalone || "${addon##*/}" != virtual-lan ]]; then
            echo "Unexpected bundled addon in $package: ${addon##*/}" >&2
            exit 1
        fi
    done
}
case "$platform" in
    linux)
        for arch in aarch64 x86_64; do
            unpack_desktop "$prefix-linux-$arch.zip" "$tmp/$arch"
        done
        # Both packages share the launcher and resources. Only the binaries vary.
        cp -R "$tmp/aarch64/linux-aarch64" "$tmp/x86_64/"
        if [[ "$edition" = standalone ]]; then
            dir="addons/bundled/virtual-lan/bin/linux-aarch64"
            cp -R "$tmp/aarch64/$dir" "$tmp/x86_64/$dir"
        fi
        if [[ "$edition" = steam ]]; then
            pack "$tmp/x86_64" steam-linux
            exit 0
        fi
        python3 packaging/file-manifest.py "$tmp/x86_64"
        pack "$tmp/x86_64" linux-universal
        ;;
    windows)
        unpack_desktop "$prefix-windows-gnu-x86_64.zip" "$tmp/win"
        mv "$tmp/win/porthole.exe" "$tmp/win/porthole-gnu.exe"
        mv "$tmp/win/porthole.sym" "$tmp/win/porthole-gnu.sym"
        unpack_desktop "$prefix-windows-msvc-x86_64.zip" "$tmp/msvc"
        cmp "$tmp/win/steam_api64.dll" "$tmp/msvc/steam_api64.dll"
        cp "$tmp/msvc"/{porthole.exe,porthole.sym} "$tmp/win/"
        if [[ "$edition" = steam ]]; then
            pack "$tmp/win" steam-windows
            exit 0
        fi
        python3 packaging/file-manifest.py "$tmp/win"
        pack "$tmp/win" windows-x86_64
        ;;
    macos)
        for arch in aarch64 x86_64; do
            unpack_desktop "$prefix-macos-$arch.zip" "$tmp/$arch" Porthole.app/Contents/Resources/
        done
        cp -R "$tmp/aarch64" "$tmp/universal"
        bundle=Porthole.app/Contents
        lipo -create "$tmp/"{aarch64,x86_64}"/$bundle/MacOS/porthole" -output "$tmp/universal/$bundle/MacOS/porthole"
        cp "$tmp/x86_64/$bundle/Resources/porthole.x86_64.sym" "$tmp/universal/$bundle/Resources/"
        binaries=("$tmp/universal/$bundle/MacOS/"{porthole,libsteam_api.dylib})
        if [[ "$edition" = standalone ]]; then
            dir="$bundle/Resources/addons/bundled/virtual-lan/bin"
            name=libporthole_lan.dylib
            dest="$tmp/universal/$dir/macos-universal/$name"
            mkdir "$tmp/universal/$dir/macos-universal"
            lipo -create "$tmp/aarch64/$dir/macos-aarch64/$name" "$tmp/x86_64/$dir/macos-x86_64/$name" -output "$dest"
            codesign -f -s - "$dest"
            rm -r -- "$tmp/universal/$dir/macos-aarch64"
            binaries+=("$dest")
            python3 packaging/file-manifest.py "$tmp/universal/$bundle/Resources"
        fi
        codesign -f -s - "$tmp/universal/Porthole.app"
        [[ "$("$tmp/universal/$bundle/MacOS/porthole" --version)" = "porthole $version" ]]
        codesign --verify --deep --strict "$tmp/universal/Porthole.app"
        python3 packaging/check-macos-target.py "$tmp/universal/$bundle/Info.plist" \
            "${binaries[@]}"
        if [[ "$edition" = steam ]]; then
            resources="$tmp/universal/$bundle/Resources"
            cp -R "$resources/porthole_actions.vdf" "$resources/controllers" "$tmp/universal/"
            ln -s "$bundle/MacOS/porthole" "$tmp/universal/porthole"
            pack "$tmp/universal" steam-macos
            exit 0
        fi
        for arch in aarch64 x86_64 universal; do
            image="$prefix-macos-$arch.dmg"
            ln -s /Applications "$tmp/$arch/Applications"
            hdiutil create -quiet -ov -format UDZO -volname Porthole -srcfolder "$tmp/$arch" "$image"
            hdiutil verify "$image"
        done
        ;;
    *) exit 2 ;;
esac
