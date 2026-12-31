"""Fail if a crate that a package links has no entry in its reviewed notices."""
import os
import re
import subprocess
import sys
from pathlib import Path

NOTICES = {
    "tokenmeter": Path("src-tauri/resources/THIRD-PARTY-NOTICES.txt"),
    # In a package for Windows and Linux only.
    "tokenmeter-server": Path("packaging/server/THIRD-PARTY-NOTICES.txt"),
}


def missing(package, notices, target):
    listed = set(re.findall(r"([A-Za-z0-9_-]+) (\d+\.\d+\.\d+[^\s,;)]*)", notices.read_text(encoding="utf-8")))
    tree = subprocess.check_output(
        ["cargo", "tree", "--locked", "-p", package, "-e", "normal", "--target", target,
         "--prefix", "none", "-f", "{p}"], text=True, encoding="utf-8")
    linked = set(re.findall(r"^(\S+) v(\S+)", tree, re.MULTILINE))
    if len(linked) < 50:
        raise SystemExit(f"Unexpected dependency list of {package} for {target}")
    return {crate for crate in linked if not crate[0].startswith("tokenmeter")} - listed


def main():
    targets = sys.argv[1:] or [os.environ["TARGET"]]
    failed = False
    for package, notices in NOTICES.items():
        used = [target for target in targets if package == "tokenmeter" or "apple" not in target]
        lacking = set().union(*(missing(package, notices, target) for target in used))
        if lacking:
            failed = True
            print(f"{package}: no notice for " + ", ".join(" ".join(crate) for crate in sorted(lacking)))
        elif used:
            print(f"{package}: every linked crate has a notice for {', '.join(used)}")
    if failed:
        raise SystemExit(1)


if __name__ == "__main__":
    main()
