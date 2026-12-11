#!/usr/bin/env python3
"""Refresh the committed third-party notices when their inputs change."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess

ROOT = Path(__file__).resolve().parents[1]
APP = ROOT / "crates/porthole-app"
APP_NOTICES = APP / "assets/third-party-licenses.txt"
STAMP = ROOT / "packaging/notices.sha256"


def fingerprint():
    files = [ROOT / "Cargo.toml", ROOT / "Cargo.lock", Path(__file__).resolve(),
             APP / "about.toml", APP / "about.hbs", APP_NOTICES]
    files.extend(ROOT.glob("crates/*/Cargo.toml"))
    for directory, children, names in os.walk(ROOT / "vendor"):
        children[:] = [name for name in children if name not in {".git", "target"}]
        for name in names:
            if name == "Cargo.toml" or name.upper().startswith(("LICENSE", "LICENCE", "COPYING", "COPYRIGHT", "NOTICE")):
                files.append(Path(directory) / name)

    digest = hashlib.sha256()
    for path in sorted(files):
        if not path.is_file():
            return None
        digest.update(path.relative_to(ROOT).as_posix().encode() + b"\0")
        digest.update(hashlib.sha256(path.read_bytes().replace(b"\r\n", b"\n")).digest())
    return digest.hexdigest() + "\n"


def clean_text(text):
    return "\n".join(line.rstrip() for line in text.splitlines()).rstrip() + "\n"


def generate():
    version = subprocess.check_output(["cargo", "about", "--version"], text=True).strip()
    if version != "cargo-about 0.9.2":
        raise SystemExit("Install cargo-about 0.9.2 to refresh the notices.")
    about = ["cargo", "about", "generate", "--fail", "--locked", "--offline"]
    desktop = subprocess.check_output(
        [*about, "--no-default-features", "--features", "gui,addons,server", "about.hbs"],
        cwd=APP, encoding="utf-8",
    )

    metadata = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--offline", "--locked", "--format-version", "1",
         "--filter-platform", "x86_64-unknown-linux-gnu"], cwd=ROOT,
    ))
    luau = next(Path(p["manifest_path"]).parent for p in metadata["packages"] if p["name"] == "luau0-src")
    luau_license = (luau / "LICENSE").read_text(encoding="utf-8").strip()
    desktop = desktop.rstrip() + "\n\nLuau and Lua\n\n" + luau_license
    APP_NOTICES.write_text(clean_text(desktop), encoding="utf-8")
    STAMP.write_text(fingerprint(), encoding="ascii")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", help="check the committed files without running cargo-about")
    args = parser.parse_args()
    if not STAMP.is_file() or STAMP.read_text(encoding="utf-8") != fingerprint():
        if args.check:
            raise SystemExit("Third-party notices are stale. Run python3 packaging/notices.py and commit the results.")
        generate()
