#!/usr/bin/env bash
# Exercise the published packages using a fresh home and a config from the Steam build.
set -euo pipefail
out=$(cd "${1:?expected release directory}" && pwd)
version=${2:?expected release version}
expected=${PORTHOLE_DEFAULT_APP_ID:-480}
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
export HOME="$work/home" XDG_CONFIG_HOME="$work/config" XDG_STATE_HOME="$work/state" XDG_CACHE_HOME="$work/cache"
mkdir -p "$HOME" "$XDG_CONFIG_HOME"
export PORTHOLE_CONFIG="$XDG_CONFIG_HOME/config.toml"
unset SteamAppId SteamGameId PORTHOLE_APP_ID PORTHOLE_ARCH
for arch in "$(uname -m)" universal; do
    dir="$work/$arch"
    unzip -q "$out/porthole-$version-linux-$arch.zip" -d "$dir"
    app="$dir/porthole"
    echo 'app_id = 4963920' > "$PORTHOLE_CONFIG"
    [[ "$("$app" --version)" == "porthole $version" ]]
    [[ "$("$app" config get standalone_app_id)" == "$expected" ]]
    "$app" config set standalone_app_id 4963920 >/dev/null
    [[ "$("$app" config get standalone_app_id)" == 4963920 ]]
    "$app" config reset standalone_app_id >/dev/null
    [[ "$("$app" config get standalone_app_id)" == "$expected" ]]
done

app="$work/universal/porthole"
[[ $(< "$work/universal/.porthole-portable") == "$version" ]]
"$app" config set ice.turn_servers turn:relay.example.test:3478 >/dev/null
"$app" config set ice.turn_users fixture-user >/dev/null
"$app" config set ice.turn_passwords fixture-password >/dev/null
"$app" config set ice.mode turn >/dev/null
[[ "$("$app" config get ice.mode)" == turn ]]
"$app" config list > "$work/settings.txt"
if grep -Eq 'fixture-password|fixture-user' "$work/settings.txt"; then
    echo "CLI config output exposed TURN credentials" >&2
    exit 1
fi
[[ $(stat -c %a "$PORTHOLE_CONFIG") == 600 ]]
printf 'Linux %s desktop package checks passed\n' "$(uname -m)"
