"""List published advisories for every crate in Cargo.lock. Run it by hand: python .github/scripts/check_advisories.py

It sends the public names and versions of the crates to the OSV database, and
nothing else. It fails if a crate that the desktop links has a vulnerability.
Notices without one, such as "unmaintained", are listed only.
"""
import json
import re
import subprocess
import urllib.request
from pathlib import Path

TARGETS = ["x86_64-pc-windows-msvc", "x86_64-unknown-linux-gnu", "aarch64-apple-darwin"]
API = "https://api.osv.dev/v1/"


def ask(path, body=None):
    data = None if body is None else json.dumps(body).encode()
    request = urllib.request.Request(
        API + path, data, {"Content-Type": "application/json", "User-Agent": "dependency-check"})
    with urllib.request.urlopen(request, timeout=60) as reply:
        return json.load(reply)


def main():
    lock = Path("Cargo.lock").read_text(encoding="utf-8")
    crates = re.findall(r'\[\[package\]\]\nname = "([^"]+)"\nversion = "([^"]+)"\nsource = ', lock)
    if len(crates) < 100:
        raise SystemExit("Unexpected form of Cargo.lock")
    linked = set()
    for target in TARGETS:
        tree = subprocess.check_output(
            ["cargo", "tree", "--locked", "-p", "tokenmeter", "-p", "tokenmeter-claude", "-e", "normal",
             "--target", target, "--prefix", "none", "-f", "{p}"], text=True, encoding="utf-8")
        linked |= set(re.findall(r"^(\S+) v(\S+)", tree, re.MULTILINE))
    queries = [{"package": {"name": name, "ecosystem": "crates.io"}, "version": version} for name, version in crates]
    failed = False
    for crate, result in zip(crates, ask("querybatch", {"queries": queries})["results"], strict=True):
        for found in result.get("vulns", []):
            advisory = ask("vulns/" + found["id"])
            notices = {a.get("database_specific", {}).get("informational") for a in advisory.get("affected", [])}
            harmful = crate in linked and None in notices
            failed |= harmful
            print(*crate, "in the desktop" if crate in linked else "not in the desktop",
                  found["id"], advisory.get("summary", ""), *filter(None, notices), sep=" | ")
    print(f"Checked {len(crates)} crates, {len(set(crates) & linked)} of them in the desktop")
    raise SystemExit(failed)


if __name__ == "__main__":
    main()
