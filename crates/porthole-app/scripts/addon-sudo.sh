# Run on the host after approval. Only sudo's askpass helper receives the card's answer.
set -eu
umask 077
dir=$(mktemp -d)
relay=
cleanup() {
    if [ -n "$relay" ]; then kill "$relay" 2>/dev/null || :; wait "$relay" 2>/dev/null || :; fi
    rm -rf -- "$dir"
}
trap cleanup EXIT
trap 'exit 1' HUP INT TERM
mkfifo "$dir/reply"
cat >"$dir/ask" <<'ASK'
#!/bin/sh
dir=${0%/*}
[ ! -e "$dir/cancel" ] || exit 1
wrong=0
[ ! -e "$dir/asked" ] || wrong=1
touch "$dir/asked"
printf '\036porthole-polkit-ask %s\n' "$wrong" >&2
IFS= read -r answer <"$dir/reply" || exit 1
case "$answer" in
    +*) printf '%s\n' "${answer#+}" ;;
    *) touch "$dir/cancel"; exit 1 ;;
esac
ASK
chmod 700 "$dir/ask"
exec 3<>"$dir/reply" 4<&0
{ while IFS= read -r line; do printf '%s\n' "$line"; done; printf '%s\n' -; } <&4 >&3 &
relay=$!
SUDO_ASKPASS="$dir/ask" sudo -A -- "$@" </dev/null 3>&- 4<&-
