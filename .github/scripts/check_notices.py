"""Fail if a crate that the desktop links has no entry in the reviewed notices."""
import os
import re
import subprocess
import sys
from pathlib import Path

NOTICES = Path("src-tauri/resources/THIRD-PARTY-NOTICES.txt")


def main():
    targets = sys.argv[1:] or [os.environ["TARGET"]]
    listed = set(re.findall(r"([A-Za-z0-9_-]+) (\d+\.\d+\.\d+[^\s,;)]*)", NOTICES.read_text(encoding="utf-8")))
    missing = set()
    for target in targets:
        tree = subprocess.check_output(
            ["cargo", "tree", "--locked", "-p", "tokenmeter", "-e", "normal", "--target", target,
             "--prefix", "none", "-f", "{p}"], text=True, encoding="utf-8")
        linked = set(re.findall(r"^(\S+) v(\S+)", tree, re.MULTILINE))
        if len(linked) < 50:
            raise SystemExit(f"Unexpected dependency list for {target}")
        missing |= {crate for crate in linked if not crate[0].startswith("tokenmeter")} - listed
    if missing:
        raise SystemExit("No notice for: " + ", ".join(f"{name} {version}" for name, version in sorted(missing)))
    print(f"Every linked crate has a notice for {', '.join(targets)}")


if __name__ == "__main__":
    main()
