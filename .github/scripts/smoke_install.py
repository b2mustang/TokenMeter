"""Install the package, open its window, update it and remove it.

Only for a disposable CI machine: it removes TokenMeter and its files. The window
is opened with every source off. A screenshot is kept with the build evidence.
"""
import os
import shutil
import signal
import struct
import subprocess
import sys
import time
import zlib
from pathlib import Path
from tempfile import TemporaryDirectory

IDENTIFIER = "com.b2mustang.tokenmeter"
NOTICES = ("THIRD-PARTY-NOTICES.txt", "RUST-STD-NOTICES.html.gz")
OUTPUT = Path("internal-artifact")


def run(*command, **options):
    return subprocess.run([str(part) for part in command], check=True, timeout=600, **options)


def text(*command):
    return run(*command, capture_output=True, text=True).stdout


def wait(what, condition, seconds=60):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        found = condition()
        if found:
            return found
        time.sleep(0.5)
    raise TimeoutError(f"Timed out: {what}")


def expect(condition, message):
    if not condition:
        raise ValueError(message)


class Windows:
    """The installer of the current user, which needs no administrator."""
    data = Path(os.environ.get("LOCALAPPDATA", "")) / IDENTIFIER
    shortcut = Path(os.environ.get("APPDATA", "")) / "Microsoft/Windows/Start Menu/Programs/TokenMeter.lnk"

    def __init__(self, package):
        self.package = package
        self.folder = None

    def registered(self):
        import winreg
        path = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\TokenMeter"
        try:
            with winreg.OpenKey(winreg.HKEY_CURRENT_USER, path) as key:
                return Path(winreg.QueryValueEx(key, "InstallLocation")[0].strip('"'))
        except FileNotFoundError:
            return None

    def install(self):
        run(self.package, "/S")
        self.folder = self.registered()
        expect(self.folder, "The installer did not register the application")
        expect(self.shortcut.is_file(), "No entry in the Start menu")
        return [self.folder / name for name in ("tokenmeter.exe", "tokenmeter-claude.exe", *NOTICES)]

    def start(self):
        self.process = subprocess.Popen([self.folder / "tokenmeter.exe"])

    def windows(self):
        import ctypes
        from ctypes import wintypes
        user = ctypes.WinDLL("user32")
        found = []

        @ctypes.WINFUNCTYPE(wintypes.BOOL, wintypes.HWND, wintypes.LPARAM)
        def visit(window, _):
            owner = wintypes.DWORD()
            user.GetWindowThreadProcessId(wintypes.HWND(window), ctypes.byref(owner))
            title = ctypes.create_unicode_buffer(100)
            user.GetWindowTextW(wintypes.HWND(window), title, 100)
            if (owner.value == self.process.pid and title.value == "TokenMeter"
                    and user.IsWindowVisible(wintypes.HWND(window))):
                found.append(window)
            return True

        user.EnumWindows(visit, 0)
        return found

    def close(self, window):
        import ctypes
        from ctypes import wintypes
        close_message = 0x0010
        ctypes.WinDLL("user32").PostMessageW(wintypes.HWND(window), close_message, 0, 0)
        expect(self.process.wait(timeout=30) == 0, "The application did not end normally")

    def screenshot(self, _, target):
        script = ("Add-Type -AssemblyName System.Windows.Forms,System.Drawing;"
                  "$a=[Windows.Forms.SystemInformation]::VirtualScreen;"
                  "$b=New-Object Drawing.Bitmap $a.Width,$a.Height;"
                  "[Drawing.Graphics]::FromImage($b).CopyFromScreen($a.Location,[Drawing.Point]::Empty,$a.Size);"
                  f"$b.Save('{target.resolve()}')")
        run("powershell", "-NoProfile", "-Command", script)

    def remove(self):
        # The uninstaller continues in a copy of itself after this returns.
        run(self.folder / "uninstall.exe", "/S")
        wait("the removal", lambda: not self.registered() and not self.folder.exists())
        expect(not self.shortcut.exists(), "The entry in the Start menu is left")


class Debian:
    data = Path.home() / ".local/share" / IDENTIFIER

    def __init__(self, package):
        self.package = package.resolve()
        self.name = text("dpkg-deb", "-f", package, "Package").strip()
        self.files = []

    def install(self):
        run("sudo", "apt-get", "install", "-y", "--reinstall", self.package)
        self.files = [Path(line) for line in text("dpkg", "-L", self.name).splitlines()]
        self.files = [path for path in self.files if path.is_file()]
        names = {path.name for path in self.files}
        expect({"tokenmeter", "tokenmeter-claude", *NOTICES} <= names, f"Files are missing: {names}")
        expect(any(path.suffix == ".desktop" for path in self.files), "No entry for the menu")
        return self.files

    def start(self):
        from Xlib import display
        self.display = display.Display()
        self.process = subprocess.Popen(["/usr/bin/tokenmeter"])

    def windows(self):
        from Xlib import X, error
        owner = self.display.intern_atom("_NET_WM_PID")
        found = []
        for window in self.display.screen().root.query_tree().children:
            try:
                pid = window.get_full_property(owner, X.AnyPropertyType)
                if (pid and pid.value[0] == self.process.pid and window.get_wm_name() == "TokenMeter"
                        and window.get_attributes().map_state == X.IsViewable):
                    found.append(window)
            except error.BadWindow:
                pass
        return found

    def close(self, window):
        from Xlib import X
        from Xlib.protocol import event
        protocols, delete = (self.display.intern_atom(name) for name in ("WM_PROTOCOLS", "WM_DELETE_WINDOW"))
        message = event.ClientMessage(window=window, client_type=protocols,
                                      data=(32, [delete, X.CurrentTime, 0, 0, 0]))
        window.send_event(message)
        self.display.flush()
        expect(self.process.wait(timeout=30) == 0, "The application did not end normally")

    def screenshot(self, window, target):
        from Xlib import X
        size = window.get_geometry()

        def pixels():
            data = window.get_image(0, 0, size.width, size.height, X.ZPixmap, 0xFFFFFFFF).data
            colors = {data[at:at + 3] for at in range(0, len(data), 4)}
            return data if len(colors) > 20 else None

        # An empty page has one color.
        data = wait("the page in the window", pixels)
        rows = bytearray()
        for row in range(size.height):
            line = data[row * size.width * 4:(row + 1) * size.width * 4]
            rgb = bytearray(size.width * 3)
            rgb[0::3], rgb[1::3], rgb[2::3] = line[2::4], line[1::4], line[0::4]
            rows += b"\0" + rgb

        def chunk(kind, body):
            return struct.pack(">I", len(body)) + kind + body + struct.pack(">I", zlib.crc32(kind + body))

        header = struct.pack(">IIBBBBB", size.width, size.height, 8, 2, 0, 0, 0)
        target.write_bytes(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header)
                           + chunk(b"IDAT", zlib.compress(bytes(rows))) + chunk(b"IEND", b""))

    def remove(self):
        run("sudo", "apt-get", "remove", "-y", self.name)
        left = [path for path in self.files if path.exists()]
        expect(not left, f"Files are left: {left}")


class MacOs:
    data = Path.home() / "Library/Application Support" / IDENTIFIER
    app = Path("/Applications/TokenMeter.app")
    # Owner and size need no permission. The title of a window would.
    source = """
import CoreGraphics
let all = CGWindowListCopyWindowInfo([.optionOnScreenOnly], kCGNullWindowID) as! [[String: Any]]
for window in all where window["kCGWindowLayer"] as? Int == 0 {
    let bounds = window["kCGWindowBounds"] as! [String: Any]
    print(window["kCGWindowOwnerPID"]!, window["kCGWindowNumber"]!, bounds["Width"]!)
}
"""

    def __init__(self, package):
        self.package = package
        self.tools = TemporaryDirectory()
        self.lister = Path(self.tools.name) / "windows"
        source = self.lister.with_suffix(".swift")
        source.write_text(self.source, encoding="utf-8")
        run("swiftc", "-o", self.lister, source)

    def install(self):
        with TemporaryDirectory() as mount:
            run("hdiutil", "attach", "-readonly", "-nobrowse", "-mountpoint", mount, self.package)
            try:
                run("ditto", Path(mount) / self.app.name, self.app)
            finally:
                run("hdiutil", "detach", mount)
        contents = self.app / "Contents"
        return ([contents / "MacOS" / name for name in ("tokenmeter", "tokenmeter-claude")]
                + [contents / "Resources" / name for name in NOTICES])

    def pids(self):
        found = subprocess.run(["pgrep", "-x", "tokenmeter"], capture_output=True, text=True, timeout=30)
        return [int(pid) for pid in found.stdout.split()]

    def start(self):
        run("open", self.app)

    def windows(self):
        pids = self.pids()
        rows = [line.split() for line in text(self.lister).splitlines()]
        return [(int(pid), number) for pid, number, width in rows if int(pid) in pids and float(width) >= 360]

    def close(self, window):
        # Its close button would need the permission to control other programs.
        os.kill(window[0], signal.SIGTERM)
        wait("the end of the application", lambda: not self.pids(), 30)

    def screenshot(self, window, target):
        run("screencapture", "-x", f"-l{window[1]}", target)

    def remove(self):
        shutil.rmtree(self.app)


def use(system, name):
    system.start()
    window = wait("the window", system.windows)[0]
    # Time for the page, and for a failure right after the start.
    time.sleep(8)
    expect(system.windows(), "The window disappeared")
    target = OUTPUT / f"{name}.png"
    try:
        system.screenshot(window, target)
    except subprocess.SubprocessError as error:
        print(f"No screenshot: {error}")
    system.close(window)


def main():
    if os.environ.get("RUNNER_ENVIRONMENT") != "github-hosted":
        sys.exit("This installs and removes TokenMeter. It runs only on a disposable CI machine.")
    bundle = os.environ["BUNDLE"]
    pattern, kind = {"nsis": ("*.exe", Windows), "deb": ("*.deb", Debian), "dmg": ("*.dmg", MacOs)}[bundle]
    folder = Path("target") / os.environ["TARGET"] / "release/bundle" / bundle
    package, = folder.glob(pattern)
    system = kind(package)
    collected = system.data / "data"
    kept = collected / "synthetic.txt"

    missing = [path for path in system.install() if not path.is_file()]
    expect(not missing, f"Files are missing: {missing}")
    use(system, "window-installed")
    expect(not collected.exists(), "Something was stored before a source was turned on")

    collected.mkdir(parents=True)
    kept.write_text("synthetic", encoding="ascii")
    system.install()
    use(system, "window-updated")
    system.remove()
    expect(kept.read_text(encoding="ascii") == "synthetic", "The user's history did not survive")

    line = ("Installed, opened, closed, updated and removed the package. Nothing was stored "
            "before the first consent, and stored data survived the update and the removal.")
    print(line)
    with (OUTPUT / "build-evidence.txt").open("a", encoding="utf-8") as file:
        print(line, file=file)


if __name__ == "__main__":
    main()
