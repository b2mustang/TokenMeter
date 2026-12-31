"""Make the package of the server from a finished release build.

Usage: python packaging/server/build.py TARGET
Reads and writes in Cargo's target folder. Windows needs the NSIS that the Tauri
bundler has downloaded for the package of the desktop, Linux needs dpkg-deb.
"""
import json
import os
import shutil
import subprocess
import sys
from pathlib import Path
from tempfile import TemporaryDirectory

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
NOTICES = (HERE / "THIRD-PARTY-NOTICES.txt", ROOT / "src-tauri/resources/RUST-STD-NOTICES.html.gz")
VERSION = json.loads((ROOT / "src-tauri/tauri.conf.json").read_text(encoding="utf-8"))["version"]
CONTROL = """\
Package: tokenmeter-server
Version: {version}
Architecture: amd64
Maintainer: TokenMeter <https://github.com/b2mustang/TokenMeter>
Installed-Size: {size}
Depends: adduser, libc6 (>= 2.35), libgcc-s1
Section: net
Priority: optional
Homepage: https://github.com/b2mustang/TokenMeter
Description: Server for TokenMeter reports in a company's own network
 Collects how many tokens each person uses on which models. It does not start
 before an administrator has set it up.
"""


def copy(source, target, mode):
    target.parent.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(source, target)
    target.chmod(mode)


def windows(program, output, work):
    for file in (program, *NOTICES):
        shutil.copy2(file, work)
    tools = Path(os.environ["LOCALAPPDATA"]) / "tauri"
    makensis = max(tools.glob("NSIS*/makensis.exe"), default=None)
    if not makensis:
        raise SystemExit("Build the package of the desktop first. It downloads NSIS.")
    package = output / f"TokenMeter-Server_{VERSION}_x64-setup.exe"
    # Warnings are errors, because a wrong installer changes a whole computer.
    subprocess.run([makensis, "/V2", "/WX", f"/DVERSION={VERSION}", f"/DFILES={work}",
                    f"/DOUTPUT={package}", HERE / "tokenmeter-server.nsi"], check=True)
    return package


def debian(program, output, work):
    # The folder from tempfile is private, and it becomes the root of the system.
    work.chmod(0o755)
    copy(program, work / "usr/bin/tokenmeter-server", 0o755)
    copy(HERE / "tokenmeter-server.service", work / "usr/lib/systemd/system/tokenmeter-server.service", 0o644)
    for notice in NOTICES:
        copy(notice, work / "usr/share/doc/tokenmeter-server" / notice.name, 0o644)
    size = sum(path.stat().st_size for path in work.rglob("*") if path.is_file()) // 1024
    for script in ("postinst", "prerm", "postrm"):
        copy(HERE / script, work / "DEBIAN" / script, 0o755)
    (work / "DEBIAN/control").write_text(CONTROL.format(version=VERSION, size=size), encoding="utf-8")
    for folder in work.rglob("*"):
        if folder.is_dir():
            folder.chmod(0o755)
    package = output / f"tokenmeter-server_{VERSION}_amd64.deb"
    subprocess.run(["dpkg-deb", "--root-owner-group", "-Zxz", "--build", work, package], check=True)
    return package


def main():
    target, = sys.argv[1:]
    release = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")).resolve() / target / "release"
    output = release / "bundle/server"
    output.mkdir(parents=True, exist_ok=True)
    program, build = {
        "x86_64-pc-windows-msvc": ("tokenmeter-server.exe", windows),
        "x86_64-unknown-linux-gnu": ("tokenmeter-server", debian),
    }[target]
    with TemporaryDirectory() as work:
        print(build(release / program, output, Path(work)))


if __name__ == "__main__":
    main()
