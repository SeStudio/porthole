#!/bin/sh
# Porthole firewall helper.
#
# Shipped ALONGSIDE the binary so you can read exactly what it does and, if something is wrong on
# your setup, run or fix it yourself. Porthole invokes it with one elevation prompt; you can also
# run it by hand as root (sudo / pkexec).
#
# It only ever touches rules it OWNS:
#   - nftables: a dedicated `inet porthole` table (deleting it removes everything we added).
#   - iptables: rules carrying the `porthole` comment (we delete by that comment only).
#   - firewalld: rich rules recorded in our own state file (below) so we remove exactly ours.
# It never edits your other rules.
#
# Usage (as root):
#   porthole-firewall.sh apply   < rules      # make the firewall hold EXACTLY these rules
#   porthole-firewall.sh clear                # remove every porthole rule
#   porthole-firewall.sh list                 # show the porthole rules we manage
#   porthole-firewall.sh check   < rules      # echo back the rules whose port is ALREADY allowed
#   porthole-firewall.sh backend              # print which backend would be used
#
# `check` is a best-effort, NON-root query so the app can avoid asking to open a port that is
# already open (by any rule, not just ours). Only firewalld can be queried without root; for
# iptables/nftables, reading the ruleset needs root, so `check` reports nothing there and the app
# asks as usual - it never guesses a port is open when it might not be.
#
# `rules` on stdin is one rule per line:  <tcp|udp> <port|all> <source-ip-or-CIDR|any>
#   e.g.   udp 27015 192.168.1.10
#          tcp all any
#
# Backend: firewalld if it is running, else iptables, else nftables.
#
# iptables is preferred over nft on purpose. Our goal is to ALLOW discovery traffic that another
# firewall (commonly ufw) is dropping, and `iptables -I INPUT -j ACCEPT` inserts a TERMINATING
# accept at the top of the single INPUT chain, so it reliably sits above ufw - even when `iptables`
# is really iptables-nft. A separate nftables table cannot do that: base chains are independent, so
# our accept there does not override another table's drop. nft is the last-resort fallback for a
# host with no iptables at all; edit the order below if your setup differs.
set -eu

TAG=porthole
STATE=/var/lib/porthole/firewalld.rules   # only used by the firewalld path

die() { echo "porthole-firewall: $*" >&2; exit 1; }

# Optional leading `--backend=auto|firewalld|nft|iptables` forces the backend (the app passes what
# the user picked); anything else auto-detects. Passed as an ARG, not an env var, because pkexec
# resets the environment.
BACKEND_OVERRIDE=""
case "${1:-}" in
  --backend=*) BACKEND_OVERRIDE="${1#--backend=}"; shift ;;
esac

backend() {
  case "$BACKEND_OVERRIDE" in
    firewalld|nft|iptables) echo "$BACKEND_OVERRIDE"; return ;;
  esac
  if command -v firewall-cmd >/dev/null 2>&1 && firewall-cmd --state 2>/dev/null | grep -q running; then
    echo firewalld
  elif command -v iptables >/dev/null 2>&1; then
    echo iptables
  elif command -v nft >/dev/null 2>&1; then
    echo nft
  else
    echo none
  fi
}

# Reject anything that is not a plain token, so a hand-edited rules line can never inject shell or
# nft syntax. Ports are digits or "all"; sources are [0-9./:] or "any"; proto is tcp/udp.
valid_proto() { [ "$1" = tcp ] || [ "$1" = udp ]; }
valid_port()  { [ "$1" = all ] || echo "$1" | grep -Eq '^[0-9]{1,5}$'; }
valid_src()   { [ "$1" = any ] || echo "$1" | grep -Eq '^[0-9a-fA-F.:/]+$'; }

# ---- nftables ----

nft_clear() { nft delete table inet porthole 2>/dev/null || true; }

nft_apply() {
  # Rebuild our table from scratch each time (idempotent); nft cannot delete a rule by spec.
  script="add table inet porthole
delete table inet porthole
add table inet porthole
add chain inet porthole input { type filter hook input priority -1 ; policy accept ; }
"
  while read -r proto port src; do
    [ -n "${proto:-}" ] || continue
    saddr=""; [ "$src" = any ] || saddr="ip saddr $src "
    if [ "$port" = all ]; then
      match="meta l4proto $proto"
    else
      match="$proto dport $port"
    fi
    script="${script}add rule inet porthole input ${match} ${saddr}accept comment \"$TAG\"
"
  done
  printf '%s' "$script" | nft -f -
}

# ---- iptables ----

ipt_clear() {
  # Remove our INPUT rules BY LINE NUMBER. This is robust across iptables-legacy and iptables-nft
  # and independent of how the comment is quoted/rendered: the older approach reconstructed a `-D`
  # from `iptables-save` output, but on iptables-nft the reconstructed spec / comment quoting did
  # not reliably match, so the delete failed silently and the rule stayed. Here we list the INPUT
  # rules with numbers, take ONLY the ones carrying our /* porthole */ comment, and delete them
  # highest-number-first so removing one never shifts the numbers of those still to delete.
  iptables -L INPUT -n --line-numbers 2>/dev/null | grep -F "/* $TAG */" | awk '{print $1}' \
    | sort -rn | while read -r n; do
    [ -n "$n" ] || continue
    iptables -D INPUT "$n" 2>/dev/null || true
  done
}

ipt_apply() {
  while read -r proto port src; do
    [ -n "${proto:-}" ] || continue
    set -- iptables -I INPUT -p "$proto"
    [ "$src" = any ] || set -- "$@" -s "$src"
    [ "$port" = all ] || set -- "$@" --dport "$port"
    set -- "$@" -m comment --comment "$TAG" -j ACCEPT
    "$@"
  done
}

# ---- firewalld ----
# Rich rules cannot carry a tag, so we record the exact specs we add in $STATE and remove precisely
# those on the next apply. --permanent keeps them across reloads; a runtime copy takes effect now.

fwd_rich() { # proto port src -> a rich-rule string
  src=$3; s=""; [ "$src" = any ] || s="source address=\"$src\" "
  if [ "$2" = all ]; then
    echo "rule family=ipv4 ${s}protocol value=\"$1\" accept"
  else
    echo "rule family=ipv4 ${s}port port=\"$2\" protocol=\"$1\" accept"
  fi
}

# Zone bound to the interface that carries LAN traffic (the default route's device), so rules land
# on the interface players actually reach us on, not just firewalld's default zone (desktops often
# put the LAN NIC in a non-default zone like "home"). Empty if it cannot be resolved, which falls
# back to the default zone - the previous behaviour.
lan_zone() {
  iface=$(ip route show default 2>/dev/null | awk '{for(i=1;i<=NF;i++) if($i=="dev"){print $(i+1); exit}}')
  [ -n "$iface" ] || return 0
  z=$(firewall-cmd --get-zone-of-interface="$iface" 2>/dev/null || true)
  # An unbound interface prints the two-word sentinel "no zone"; emit only a clean single-word zone
  # name, else nothing, so apply/clear/check fall back to the default zone AND the unquoted $zopt
  # below never word-splits a multi-word value into a bogus --zone=no + zone argument pair.
  case "$z" in
    '' | *[!A-Za-z0-9_-]*) ;;
    *) printf '%s' "$z" ;;
  esac
}

fwd_clear() {
  [ -f "$STATE" ] || return 0
  while IFS="$(printf '\t')" read -r zone rich; do
    # Legacy lines (pre-zone) hold just the rich rule; treat them as default zone.
    [ -n "$rich" ] || { rich=$zone; zone="-"; }
    [ -n "$rich" ] || continue
    zopt=""; [ "$zone" != "-" ] && [ -n "$zone" ] && zopt="--zone=$zone"
    firewall-cmd --permanent $zopt --remove-rich-rule="$rich" >/dev/null 2>&1 || true
    firewall-cmd $zopt --remove-rich-rule="$rich" >/dev/null 2>&1 || true
  done < "$STATE"
  : > "$STATE"
}

fwd_apply() {
  mkdir -p "$(dirname "$STATE")"
  fwd_clear
  : > "$STATE"
  zone=$(lan_zone)
  # Resolve the fallback to the CONCRETE default zone name, not the empty/relative form: STATE must
  # record the exact zone the rule lands in, so a later `firewall-cmd --set-default-zone` cannot make
  # a subsequent clear target the new default and orphan (and then duplicate) this rule in the old one.
  [ -n "$zone" ] || zone=$(firewall-cmd --get-default-zone 2>/dev/null || true)
  zopt=""; [ -n "$zone" ] && zopt="--zone=$zone"
  while read -r proto port src; do
    [ -n "${proto:-}" ] || continue
    rich=$(fwd_rich "$proto" "$port" "$src")
    firewall-cmd --permanent $zopt --add-rich-rule="$rich" >/dev/null
    firewall-cmd $zopt --add-rich-rule="$rich" >/dev/null 2>&1 || true
    printf '%s\t%s\n' "${zone:--}" "$rich" >> "$STATE"
  done
}

# ---- driver ----

read_rules() {
  # Echo only well-formed lines, so a malformed stdin line is dropped, not passed to the backend.
  while read -r proto port src rest; do
    [ -n "${proto:-}" ] || continue
    valid_proto "$proto" || die "bad protocol: $proto"
    valid_port "$port"   || die "bad port: $port"
    valid_src "$src"     || die "bad source: $src"
    echo "$proto $port $src"
  done
}

cmd=${1:-}
be=$(backend)
case "$cmd" in
  backend) echo "$be" ;;
  clear)
    case "$be" in nft) nft_clear ;; iptables) ipt_clear ;; firewalld) fwd_clear ;; none) die "no supported firewall found" ;; esac
    ;;
  apply)
    [ "$be" = none ] && die "no supported firewall found (need nft, iptables, or firewalld)"
    rules=$(read_rules)
    case "$be" in
      nft)       printf '%s\n' "$rules" | nft_apply ;;
      iptables)  ipt_clear; printf '%s\n' "$rules" | ipt_apply ;;
      firewalld) printf '%s\n' "$rules" | fwd_apply ;;
    esac
    ;;
  list)
    case "$be" in
      nft)       nft list table inet porthole 2>/dev/null || echo "(no porthole rules)" ;;
      iptables)  iptables-save 2>/dev/null | grep -- "--comment \"$TAG\"" || echo "(no porthole rules)" ;;
      firewalld) [ -f "$STATE" ] && cat "$STATE" || echo "(no porthole rules)" ;;
      none)      echo "(no supported firewall found)" ;;
    esac
    ;;
  check)
    # Echo back each requested rule whose port is ALREADY allowed, so the app skips prompting for it.
    # firewalld answers queries for an active user without root; query-port is authoritative for a
    # direct port rule (a port opened via a service/rich-rule may be missed -> the app just asks,
    # which is safe). iptables/nft need root to read, so we report nothing rather than risk a wrong
    # "already open" that would leave a port silently blocked with no prompt.
    zone=$(lan_zone)
    zopt=""; [ -n "$zone" ] && zopt="--zone=$zone"
    read_rules | while read -r proto port src; do
      [ -n "${proto:-}" ] || continue
      [ "$port" = all ] && continue
      case "$be" in
        firewalld)
          # Query the LAN interface's zone, not just the default one, so we do not falsely report a
          # port "already open" (open in the default zone but blocked on the LAN interface's zone),
          # which would leave it silently blocked with no prompt.
          if firewall-cmd $zopt --query-port="$port/$proto" >/dev/null 2>&1; then
            echo "$proto $port $src"
          fi
          ;;
      esac
    done
    ;;
  *) die "usage: porthole-firewall.sh apply|clear|list|check|backend" ;;
esac
