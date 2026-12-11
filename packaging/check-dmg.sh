#!/usr/bin/env bash
# Check the image a player downloads and the copy that would land in Applications.
set -euo pipefail
image=${1:?expected a DMG}
version=${2:?expected the release version}
work=$(mktemp -d)
mount="$work/mount"
mounted=false
cleanup() {
    if $mounted; then hdiutil detach "$mount" || return 1; fi
    rm -rf -- "$work"
}
trap cleanup EXIT
mkdir "$mount" "$work/Applications"
hdiutil attach -readonly -nobrowse -mountpoint "$mount" "$image" >/dev/null
mounted=true
[[ -L "$mount/Applications" && "$(readlink "$mount/Applications")" = /Applications ]]
ditto "$mount/Porthole.app" "$work/Applications/Porthole.app"
hdiutil detach "$mount" >/dev/null
mounted=false
app="$work/Applications/Porthole.app"
exe="$app/Contents/MacOS/porthole"
codesign --verify --deep --strict "$app"
[[ "$(/usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$app/Contents/Info.plist")" = org.sestudio.porthole ]]
[[ "$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$app/Contents/Info.plist")" = "$version" ]]
cpus=(arm64 x86_64)
if [[ $# -eq 3 ]]; then cpus=("$3"); fi
for cpu in "${cpus[@]}"; do
    lipo "$exe" -verify_arch "$cpu"
done
mkdir -p "$work/home"
export HOME="$work/home" PORTHOLE_CONFIG="$work/config.toml"
unset SteamAppId SteamGameId PORTHOLE_APP_ID
[[ "$("$exe" --version)" = "porthole $version" ]]
expected=$("$exe" config get standalone_app_id)
[[ "$expected" =~ ^[1-9][0-9]*$ ]]
echo 'app_id = 4963920' > "$PORTHOLE_CONFIG"
[[ "$("$exe" config get standalone_app_id)" = "$expected" ]]
