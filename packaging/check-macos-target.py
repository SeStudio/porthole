"""Check both slices of every shipped binary against the app's minimum macOS version."""

import plistlib
import re
import subprocess
import sys
from pathlib import Path


def version(value):
    major, minor, patch = (value.split(".") + ["0", "0"])[:3]
    return int(major), int(minor), int(patch)


with Path(sys.argv[1]).open("rb") as plist:
    minimum = plistlib.load(plist)["LSMinimumSystemVersion"]

for binary in sys.argv[2:]:
    for cpu in ("arm64", "x86_64"):
        commands = subprocess.check_output(["otool", "-arch", cpu, "-l", binary], text=True)
        for command in commands.split("Load command "):
            if re.search(r"^\s*cmd LC_BUILD_VERSION$", command, re.M):
                field = "minos"
            elif re.search(r"^\s*cmd LC_VERSION_MIN_MACOSX$", command, re.M):
                field = "version"
            else:
                continue
            match = re.search(rf"^\s*{field}\s+([0-9.]+)$", command, re.M)
            if match:
                target = match[1]
                break
        else:
            sys.exit(f"{binary} ({cpu}) has no macOS deployment target")
        if version(target) > version(minimum):
            sys.exit(f"{binary} ({cpu}) requires macOS {target}, above the declared {minimum}")
