#!/usr/bin/env bash
# Build one release slice. See packaging/README.md for prerequisites.
set -euo pipefail
cd "$(dirname "$0")/.."
platform=${1:?expected linux, windows-gnu, windows-msvc, or macos}
arch=${2:?expected x86_64 or aarch64}
case "$arch" in x86_64|aarch64) ;; *) exit 2 ;; esac
edition=${PORTHOLE_EDITION:-standalone}
case "$edition" in
    standalone) features=gui,addons; out=${PORTHOLE_OUT:-"$PWD/dist"} ;;
    steam) features=gui,addons,steam-edition; out=${PORTHOLE_OUT:-"$PWD/dist/steam"} ;;
    *) echo "Unknown edition: $edition" >&2; exit 2 ;;
esac
version=$(sed -n '/^\[workspace.package\]/,/^\[/{s/^version = "\([^"]*\)"/\1/p;}' Cargo.toml)
test -n "$version"
mkdir -p "$out"
out=$(cd "$out" && pwd)
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
if [[ -e .git ]] && git rev-parse --verify HEAD >/dev/null 2>&1; then
    PORTHOLE_GIT_HASH=${PORTHOLE_GIT_HASH:-$(git rev-parse --short HEAD)}
    SOURCE_DATE_EPOCH=${SOURCE_DATE_EPOCH:-$(git log -1 --format=%ct)}
    export PORTHOLE_GIT_HASH SOURCE_DATE_EPOCH
fi
export LC_ALL=C
assets=crates/porthole-app/assets
stage="$tmp/app"
mkdir -p "$stage"
cargo_cmd=(cargo build)
case "$platform" in
    linux)
        triple=$arch-unknown-linux-gnu
        cargo_cmd=(cargo zigbuild)
        target="$triple.2.17"
        suffix=so
        prefix=lib
        shim=libsteam_api.so
        native=linux-$arch
        gui="$stage/$native"
        res=$stage
        exe=porthole
        ;;
    windows-gnu|windows-msvc)
        export AV_PAD_MB=78
        test "$arch" = x86_64
        triple=$arch-pc-windows-${platform#windows-}
        target=$triple
        if [[ "$platform" = windows-msvc ]]; then cargo_cmd=(cargo xwin build); fi
        suffix=dll
        prefix=
        shim=steam_api64.dll
        native=windows-x86_64
        res=$stage
        gui=$stage
        exe=porthole.exe
        ;;
    macos)
        export MACOSX_DEPLOYMENT_TARGET=11.0
        triple=$arch-apple-darwin
        target=$triple
        suffix=dylib
        prefix=lib
        shim=libsteam_api.dylib
        native=macos-$arch
        gui="$stage/Porthole.app/Contents/MacOS"
        res="$stage/Porthole.app/Contents/Resources"
        exe=porthole
        ;;
    *) echo "Unknown platform: $platform" >&2; exit 2 ;;
esac
# Luau includes __FILE__ in its diagnostics.
flag=-ffile-prefix-map
if [[ "$platform" = windows-msvc ]]; then flag=/clang:-ffile-prefix-map; fi
native_paths="$flag=${CARGO_HOME:-$HOME/.cargo}=/cargo $flag=$PWD=/source"
export CFLAGS="${CFLAGS:-} $native_paths"
export CXXFLAGS="${CXXFLAGS:-} $native_paths"
build() {
    "${cargo_cmd[@]}" --locked --release --target "$target" "$@" 2>&1 | tee "$tmp/cargo.log"
    if grep -q '^warning:' "$tmp/cargo.log"; then return 1; fi
}
dir="${CARGO_TARGET_DIR:-target}/$triple/release"
mkdir -p "$gui" "$res"
stage_exe() {
    local dest=$1 sym=$2
    cp "$dir/$exe" "$dest"
    local input=("$dir/$exe")
    if [[ "$platform" = macos ]]; then
        dsymutil "$dir/$exe" -o "$tmp/porthole.dSYM"
        input=("$tmp/porthole.dSYM" "$dir/$exe")
    fi
    dump_syms "${input[@]}" | awk -v source="$PWD/" -v home="$HOME/" -f packaging/symbols.awk > "$sym"
    grep '^FUNC ' "$sym" > /dev/null
    case "$platform" in
        linux) llvm-strip --strip-all "$dest" ;;
        windows-gnu) x86_64-w64-mingw32-strip --strip-all "$dest" ;;
        macos) strip -S "$dest" ;;
    esac
}
archive() {
    (cd "$1" && zip -qry "$tmp/new.zip" .)
    mv "$tmp/new.zip" "$out/porthole-$version-$2.zip"
}
check_mac_binary() {
    local binary=$1 cpu=$arch
    if [[ "$cpu" = aarch64 ]]; then cpu=arm64; fi
    lipo "$binary" -verify_arch "$cpu"
    otool -L "$binary" | grep -F '@loader_path/libsteam_api.dylib (' >/dev/null
}
copy_license() {
    cp LICENSE "$assets/third-party-licenses.txt" "$1/"
    cp LICENSE-ASSETS "$1/"
}
build -p porthole-app --bin porthole --no-default-features --features "$features"
sym="$gui/porthole.sym"
if [[ "$platform" = macos ]]; then sym="$res/porthole.$arch.sym"; fi
stage_exe "$gui/$exe" "$sym"
cp "$dir/$shim" "$gui/"
copy_license "$res"
cp -R "$assets/steam_input/." "$res/"
binaries=("$gui/$exe" "$gui/$shim")
if [[ "$edition" = standalone && "$platform" != windows-msvc ]]; then
    build --lib -p porthole-lan
    mkdir -p "$res/addons/bundled"
    cp -R addons/bundled/virtual-lan "$res/addons/bundled/"
    find "$res/addons" -type f -name '*.md' -delete
    dst="$res/addons/bundled/virtual-lan/bin/$native"
    mkdir -p "$dst"
    lib="${prefix}porthole_lan.$suffix"
    cp "$dir/$lib" "$dst/"
    case "$platform" in
        macos)
            strip -S "$dst/$lib"
            install_name_tool -id "@rpath/$lib" "$dst/$lib"
            codesign -f -s - "$dst/$lib"
            ;;
        windows-gnu) x86_64-w64-mingw32-strip --strip-unneeded "$dst/$lib" ;;
        *) llvm-strip --strip-unneeded "$dst/$lib" ;;
    esac
    if grep -aFq -- "$HOME/" "$dst/$lib"; then
        echo "Build path found in $lib. Rebuild the native library with a clean target directory." >&2
        exit 1
    fi
    binaries+=("$dst/$lib")
fi
case "$platform" in
    linux)
        if [[ "$edition" = standalone ]]; then
            if [[ "$arch" = x86_64 ]]; then install -m755 packaging/install-steam-runtime.sh "$stage/"; fi
            printf '%s\n' "$version" > "$stage/.porthole-portable"
        fi
        install -m755 crates/porthole-app/scripts/{porthole,porthole-firewall.sh} "$stage/"
        install -m644 "$assets/icon.png" "$stage/porthole.png"
        install -m644 packaging/org.sestudio.porthole.desktop "$stage/"
        machine=AArch64
        if [[ "$arch" = x86_64 ]]; then machine='Advanced Micro Devices X86-64'; fi
        for elf in "${binaries[@]}"; do
            readelf -h "$elf" | grep -E "Machine:[[:space:]]+$machine$" > /dev/null
            highest=$(readelf --version-info "$elf" | grep -oE 'GLIBC_[0-9.]+' | sort -Vu | tail -1)
            [[ "$(printf '%s\n' "$highest" GLIBC_2.17 | sort -V | tail -1)" = GLIBC_2.17 ]] || {
                echo "$elf requires $highest" >&2
                exit 1
            }
        done
        ;;
    windows-gnu)
        if [[ "$edition" = standalone ]]; then
            cp packaging/install-steam-runtime.ps1 "$stage/"
            curl --fail --location --retry 3 https://build.openvpn.net/downloads/releases/tap-windows-9.24.7-I601-Win10.exe -o "$tmp/tap.exe"
            (cd "$tmp" && echo '1c44e77ab148ddfb174de8041100efc38c4f23500183faff88f9badac5782e3c  tap.exe' | sha256sum -c -)
            7z x -aos "-o$tmp/tap" "$tmp/tap.exe" driver license.txt > /dev/null
            dst="$res/addons/bundled/virtual-lan/bin/$native/driver"
            mkdir -p "$dst"
            cp "$tmp/tap/driver"/{OemVista.inf,tap0901.cat,tap0901.sys} "$tmp/tap/license.txt" "$dst/"
            (cd "$dst" && sha256sum --check - <<'TAP'
e9302777d6a7cf5499d985a14efc367b7cd71c354cff1fcfcbb272c030219bdf  OemVista.inf
88f01fb097f7d71443af74572eac32e94d44d919ea5b837ec0966c30e2167fc4  tap0901.cat
38f952022415ea1e512303da81aff4d97e458431d5d0ae5bbf7a077dfc4f50ce  tap0901.sys
TAP
            )
            mkdir -p "$stage/sources"
            packaging/tap-source.sh "$stage/sources/tap-windows6-9.24.7.tar.gz"
        fi
        if command -v dpkg-query >/dev/null; then
            licenses="$stage/licenses"
            mkdir -p "$licenses"
            for lib in libstdc++.a libwinpthread.a libgcc.a libgcc_eh.a; do
                path=$(realpath "$(x86_64-w64-mingw32-g++ -print-file-name="$lib")")
                package=$(dpkg-query -S "$path" | sed -n '1s/: .*//p')
                test -n "$package"
                name=${package%%:*}
                cp -L "/usr/share/doc/$name/copyright" "$licenses/$name.txt"
                dpkg-query -W -f='${source:Package} ${source:Version}\n' "$package" >> "$tmp/mingw-sources"
            done
            sort -u "$tmp/mingw-sources" > "$licenses/mingw-source-packages.txt"
        fi
        for pe in "${binaries[@]}"; do
            x86_64-w64-mingw32-objdump -p "$pe" > "$tmp/imports"
            if grep -Ei 'DLL Name: (libstdc\+\+|libgcc|libwinpthread)' "$tmp/imports"; then exit 1; fi
        done
        ;;
    macos)
        check_mac_binary "$gui/$exe"
        cpu=$arch
        if [[ "$cpu" = aarch64 ]]; then cpu=arm64; fi
        for binary in "${binaries[@]}"; do lipo "$binary" -verify_arch "$cpu"; done
        cp "$assets/porthole.icns" "$res/"
        sed "s/@VERSION@/$version/g" packaging/Info.plist > "$res/../Info.plist"
        if [[ "$edition" = standalone ]]; then python3 packaging/file-manifest.py "$res"; fi
        codesign -f -s - "$stage/Porthole.app"
        codesign --verify --deep --strict "$stage/Porthole.app"
        if [[ "$cpu" = "$(uname -m)" ]]; then [[ "$("$gui/$exe" --version)" = "porthole $version" ]]; fi
        ;;
esac
if [[ "$edition" = standalone && "$platform" = linux ]]; then
    python3 packaging/file-manifest.py "$stage"
fi
if [[ "$platform" = windows-* ]]; then
    bash packaging/windows-finalize.sh "$gui/$exe"
fi
archive "$stage" "$platform-$arch"
