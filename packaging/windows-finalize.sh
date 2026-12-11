#!/usr/bin/env bash
# Finalize Windows release binaries.
set -euo pipefail
scrub_home() {
    local bin="$1"
    [[ -f "$bin" ]] || return 0
    python3 - "$bin" "$HOME" <<'PY'
import sys
p, home = sys.argv[1], sys.argv[2]
if len(home) < 2:
    sys.exit(0)
data = open(p, 'rb').read()
# Scrub the build path in every encoding it can survive in: the literal path, AND
# the underscore-mangled form MinGW bakes into import-library head symbols
# (/home/user -> _home_user), which neither trim-paths nor a literal-$HOME search
# reaches. Each replacement keeps the exact byte length so no offsets shift.
changed = False
for sep in ('/', '_'):
    needle = home.replace('/', sep).encode()
    if needle not in data:
        continue
    s = sep.encode()
    repl = (s + b'build' + s * len(home))[:len(needle)]
    data = data.replace(needle, repl)
    changed = True
if changed:
    open(p, 'wb').write(data)
    print(f"  scrubbed build path from {p}")
PY
}

# set_pe_checksum <exe> : write a valid PE OptionalHeader.CheckSum. lld-link leaves it 0x0 and mingw
# ld never computes one; a zeroed checksum is a minor AV-ML anomaly (real releases set it). Run LAST,
# after strip + scrub, since it must hash the FINAL bytes. Standard CheckSumMappedFile algorithm.
set_pe_checksum() {
    local f="$1"
    [[ -f "$f" ]] || return 0
    python3 - "$f" <<'PY'
import sys, struct, numpy as np
p = sys.argv[1]
d = bytearray(open(p, 'rb').read())
pe = struct.unpack_from('<I', d, 0x3c)[0]
off = pe + 24 + 0x40  # OptionalHeader.CheckSum (PE32+)
struct.pack_into('<I', d, off, 0)  # zero the field so it contributes nothing
n = len(d) - (len(d) % 2)
# Sum 16-bit little-endian words at C speed (numpy), then fold the carries into 16 bits. The
# per-byte Python loop this replaced took minutes on a 400 MB unstripped exe.
s = int(np.frombuffer(bytes(d[:n]), dtype='<u2').sum(dtype=np.uint64))
if len(d) % 2:
    s += d[-1]
while s > 0xffff:
    s = (s & 0xffff) + (s >> 16)
c = (s + len(d)) & 0xffffffff
struct.pack_into('<I', d, off, c)
open(p, 'wb').write(d)
print(f"  wrote PE checksum 0x{c:08x} to {p} ({len(d) // 1024 // 1024} MB)")
PY
}

# assert_low_entropy <exe> : FAIL the release if any PE section's byte-entropy exceeds 7.0 or the file
# carries an appended overlay - both read as packing/obfuscation to AV ML and would undo the whole
# point. Our low-FP strategy depends on a LOW average entropy (embedded DWARF on the GNU exe, a benign
# low-entropy blob on the MSVC exe), so a crate that later embeds a compressed/encrypted asset, or a
# stray overlay, must trip this gate rather than ship and re-flag. Runs on the FINAL bytes.
assert_low_entropy() {
    local f="$1"
    [[ -f "$f" ]] || return 0
    python3 - "$f" <<'PY'
import sys, struct, numpy as np
d = open(sys.argv[1], 'rb').read()
def ent(b):
    if not b:
        return 0.0
    c = np.bincount(np.frombuffer(b, dtype=np.uint8), minlength=256).astype(np.float64)
    p = c[c > 0] / len(b)
    return float(-(p * np.log2(p)).sum())
pe = struct.unpack_from('<I', d, 0x3c)[0]
nsec = struct.unpack_from('<H', d, pe + 6)[0]
opt = struct.unpack_from('<H', d, pe + 20)[0]
st = pe + 24 + opt
worst = 0.0
end = 0
for i in range(nsec):
    o = st + i * 40
    rsz = struct.unpack_from('<I', d, o + 16)[0]
    prd = struct.unpack_from('<I', d, o + 20)[0]
    if rsz:
        worst = max(worst, ent(d[prd:prd + rsz]))
        end = max(end, prd + rsz)
# GNU/binutils leaves a COFF string table after the sections (referenced by the COFF header) - it holds
# long section names like ".eh_frame" (shown as "/N") and survives --strip-all with NumberOfSymbols=0,
# so key off PointerToSymbolTable alone, not the symbol count. Its first 4 bytes are its byte length.
# This is legitimate PE structure, not a packer overlay.
ptr_sym = struct.unpack_from('<I', d, pe + 12)[0]  # COFF header at pe+4: PointerToSymbolTable
num_sym = struct.unpack_from('<I', d, pe + 16)[0]  # NumberOfSymbols (0 after strip, table still present)
if ptr_sym:
    strtab = ptr_sym + num_sym * 18
    if strtab + 4 <= len(d):
        end = max(end, strtab + struct.unpack_from('<I', d, strtab)[0])
# The file is zero-padded up to FileAlignment (OptionalHeader+36) past the last data; that tail is
# alignment, not an overlay. Round end up to the alignment boundary before measuring any real overlay.
falign = struct.unpack_from('<I', d, pe + 24 + 36)[0]
if falign:
    end = ((end + falign - 1) // falign) * falign
overlay = max(0, len(d) - end)
if worst > 7.0:
    print(f"  ENTROPY GATE FAIL: a section is {worst:.2f} (>7.0) - reads as packed/obfuscated")
    sys.exit(1)
if overlay > 0:
    print(f"  ENTROPY GATE FAIL: {overlay} bytes of overlay (appended data) - reads as a packer/installer")
    sys.exit(1)
print(f"  entropy gate OK (worst section {worst:.2f}, no overlay)")
PY
}

for binary in "$@"; do
    scrub_home "$binary"
    set_pe_checksum "$binary"
    assert_low_entropy "$binary"
done
