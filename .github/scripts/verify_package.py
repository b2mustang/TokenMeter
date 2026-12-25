"""Inspect the application inside the installer, then stage its private CI evidence."""
import hashlib
import json
import os
import plistlib
import shutil
import struct
import subprocess
from pathlib import Path
from tempfile import TemporaryDirectory
from uuid import UUID


def one(paths):
    paths = list(paths)
    if len(paths) != 1:
        raise ValueError(f"Expected one match, found {paths!r}")
    return paths[0]


def sha256(path):
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def verify_notices(directory):
    for name in ("THIRD-PARTY-NOTICES.txt", "RUST-STD-NOTICES.html.gz"):
        packed = one(directory.rglob(name))
        if sha256(packed) != sha256(Path("src-tauri/resources") / name):
            raise ValueError(f"Packaged notice differs from the reviewed file: {name}")


def verify_claude_helper(helper):
    """Run the installed helper against an isolated synthetic profile."""
    with TemporaryDirectory() as temp:
        profile = Path(temp).resolve() / "Synthetic profile Ω"
        def run(*args, data=None, check=True):
            return subprocess.run([helper, *args], input=data, text=True, capture_output=True,
                                  check=check, timeout=20)
        source = str(UUID(run("init", profile).stdout.strip()))
        callback = json.dumps({"version": "2.1.90", "transcript_path": "SYNTHETIC_PRIVATE_CANARY",
                               "rate_limits": {"five_hour": {"used_percentage": 23.5, "resets_at": 1800000000}}})
        run("capture", profile, source, data=callback)
        view = json.loads(run("read", profile, source).stdout)
        five = view["five_hour"]
        if (view["attribution"] != "unknown" or view["producer_version"] != "2.1.90"
                or view["producer_version_reviewed"] is not True or five["used_scale4"] != 235000
                or five["reset_at_ms"] != 1800000000000 or not five["stale"]
                or five["provider_measured_at_ms"] is not None or view["seven_day"]["used_scale4"] is not None):
            raise ValueError("Unexpected synthetic quota projection")
        run("revoke", profile, source)
        if run("capture", profile, source, data=callback, check=False).returncode == 0:
            raise ValueError("Revoked profile accepted a callback")
        if any(b"SYNTHETIC_PRIVATE_CANARY" in p.read_bytes() for p in profile.iterdir() if p.is_file()):
            raise ValueError("Synthetic canary reached private storage")
        print("Packaged Claude helper passed synthetic capture, import, scope, privacy and revocation checks")


def verify_windows(package, temp):
    subprocess.run(["7z", "x", "-y", f"-o{temp}", package], check=True)
    app = one(temp.rglob("tokenmeter.exe"))
    with app.open("rb") as stream:
        if stream.read(2) != b"MZ":
            raise ValueError("Missing DOS header in packaged application")
        stream.seek(0x3C)
        pointer, = struct.unpack("<I", stream.read(4))
        stream.seek(pointer)
        if stream.read(6) != b"PE\0\0\x64\x86":
            raise ValueError("Expected an AMD64 PE application inside the NSIS installer")
    verify_notices(temp)
    verify_claude_helper(one(temp.rglob("tokenmeter-claude.exe")))
    return "NSIS payload: tokenmeter.exe, PE machine 0x8664 (AMD64)"


def verify_debian(package, temp):
    architecture = subprocess.check_output(["dpkg-deb", "-f", package, "Architecture"], text=True).strip()
    if architecture != "amd64":
        raise ValueError(f"Unexpected DEB architecture {architecture}")
    subprocess.run(["dpkg-deb", "-x", package, temp], check=True)
    with (temp / "usr/bin/tokenmeter").open("rb") as stream:
        header = stream.read(20)
    if header[:6] != b"\x7fELF\x02\x01" or header[18:20] != b"\x3e\x00":
        raise ValueError("Expected a little-endian ELF64 x86-64 application in the DEB")
    verify_notices(temp)
    verify_claude_helper(temp / "usr/bin/tokenmeter-claude")
    return "DEB architecture: amd64; usr/bin/tokenmeter: ELF64 x86-64"


def verify_dmg(package, temp):
    mount = temp / "volume"
    mount.mkdir()
    subprocess.run(["hdiutil", "attach", "-readonly", "-nobrowse", "-mountpoint", mount, package], check=True)
    try:
        contents = one(mount.glob("*.app")) / "Contents"
        with (contents / "Info.plist").open("rb") as plist:
            executable = plistlib.load(plist)["CFBundleExecutable"]
        arch = subprocess.check_output(["lipo", "-archs", contents / "MacOS" / executable], text=True).strip()
        if arch != "arm64":
            raise ValueError(f"Unexpected Mach-O architecture {arch}")
        verify_notices(contents / "Resources")
        verify_claude_helper(contents / "MacOS/tokenmeter-claude")
    finally:
        subprocess.run(["hdiutil", "detach", mount], check=True)
    return "DMG application: Mach-O arm64"


def main():
    target = os.environ["TARGET"]
    bundle = os.environ["BUNDLE"]
    pattern, verify = {
        "nsis": ("*.exe", verify_windows),
        "deb": ("*.deb", verify_debian),
        "dmg": ("*.dmg", verify_dmg),
    }[bundle]
    directory = Path("target") / target / "release/bundle" / bundle
    package = one(directory.glob(pattern))
    with TemporaryDirectory() as temp:
        evidence = verify(package, Path(temp))
    output = Path("internal-artifact")
    digest = sha256(package)
    shutil.copy2(package, output / package.name)
    (output / "SHA256SUMS").write_text(f"{digest}  {package.name}\n", encoding="ascii")
    with (output / "build-evidence.txt").open("a", encoding="utf-8") as file:
        for line in (target, evidence, f"{package.name}: {package.stat().st_size} bytes, SHA-256 {digest}"):
            print(line)
            print(line, file=file)


if __name__ == "__main__":
    main()
