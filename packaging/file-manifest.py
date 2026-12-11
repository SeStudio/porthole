"""Record the files shipped in a standalone desktop package."""

import hashlib
import json
import sys
from pathlib import Path


def digest(path):
    checksum = hashlib.sha256()
    with path.open("rb") as source:
        for chunk in iter(lambda: source.read(1024 * 1024), b""):
            checksum.update(chunk)
    return checksum.hexdigest()


def inventory(root):
    manifest = root / ".porthole-files.json"
    files = {}

    def visit(directory):
        for path in directory.iterdir():
            if path == manifest or path.is_symlink():
                continue
            if path.is_dir():
                visit(path)
            elif path.is_file():
                files[path.relative_to(root).as_posix()] = digest(path)
            else:
                raise ValueError(f"Unexpected package entry: {path}")

    visit(root)
    manifest.write_bytes((json.dumps(files, indent=2, sort_keys=True) + "\n").encode())


if __name__ == "__main__":
    inventory(Path(sys.argv[1]))
