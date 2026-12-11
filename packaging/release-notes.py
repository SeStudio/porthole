"""Write the tagged version's changelog section to stdout."""

import re
import sys
import tomllib
from pathlib import Path

version = tomllib.loads(Path("Cargo.toml").read_text())["workspace"]["package"]["version"]
if not re.fullmatch(r"\d+\.\d+\.\d+", version) or sys.argv[1:] != ["v" + version]:
    sys.exit(f"Expected tag v{version}")
changelog = Path("CHANGELOG.md").read_text()
section = re.search(
    rf"^## {re.escape(version)}(?:[ \t]+[^\n]*)?\n(.*?)(?=^## |\Z)",
    changelog,
    re.MULTILINE | re.DOTALL,
)
if not section or not section[1].strip() or "unreleased" in section[0].splitlines()[0].lower():
    sys.exit(f"Add release notes under ## {version} in CHANGELOG.md before tagging")
print(section[1].strip())
