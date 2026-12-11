#!/bin/sh
set -eu
if [ "$(uname -m)" != x86_64 ]; then
    echo 'Use the native Steam client for this architecture.' >&2
    exit 1
fi
root=${XDG_DATA_HOME:-"$HOME/.local/share"}/porthole/steam-runtime
client="$root/linux64/steamclient.so"
sdk="$HOME/.steam/sdk64"
"${STEAMCMD:-steamcmd}" +force_install_dir "$root" +login anonymous +app_update 1007 validate +quit
test -s "$client"
mkdir -p "$sdk"
if [ -e "$sdk/steamclient.so" ] || [ -L "$sdk/steamclient.so" ]; then
    test -f "$sdk/steamclient.so" || { echo "Check the existing $sdk/steamclient.so link" >&2; exit 1; }
else
    ln -s "$client" "$sdk/steamclient.so"
fi
