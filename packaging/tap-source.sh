#!/usr/bin/env bash
# Include the corresponding driver source beside the signed TAP driver.
set -euo pipefail
out=${1:?expected destination .tar.gz}
repo=https://github.com/OpenVPN/tap-windows6.git
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
# 9.24.7-I601 has no upstream tag. This revision sets the April 12 driver release.
revision=eb764efe1579dc0d9d64a64186b16491af37de88
git init -q "$tmp/src"
git -C "$tmp/src" remote add origin "$repo"
git -C "$tmp/src" fetch --quiet --depth=1 origin "$revision"
test "$(git -C "$tmp/src" rev-parse FETCH_HEAD)" = "$revision"
git -C "$tmp/src" checkout --quiet --detach FETCH_HEAD
git -C "$tmp/src" submodule update --init --recursive
git -C "$tmp/src" rev-parse HEAD
(cd "$tmp/src" && git ls-files --recurse-submodules -z) |
    tar --directory="$tmp/src" --null --files-from=- --transform='s,^,tap-windows6-9.24.7/,' -czf "$out"
