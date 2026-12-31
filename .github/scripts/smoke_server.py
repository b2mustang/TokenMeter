"""Install the package of the server, run it as a service, update it and remove it.

Only for a disposable CI machine: it changes services and removes the server with
its data. Names, keys and counts are made up, and nothing leaves the machine.
"""
import hashlib
import http.client
import http.server
import json
import os
import shutil
import socket
import ssl
import subprocess
import sys
import threading
import time
import urllib.request
from pathlib import Path

from smoke_install import OUTPUT, expect, run, text, wait

PORT, MODELS_PORT = 47800, 47801
NOTICES = (Path("packaging/server/THIRD-PARTY-NOTICES.txt"),
           Path("src-tauri/resources/RUST-STD-NOTICES.html.gz"))


def sha256(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


class Windows:
    name = "TokenMeterServer"
    folder = Path(os.environ.get("ProgramFiles", "")) / "TokenMeter Server"
    data = Path(os.environ.get("ProgramData", "")) / "TokenMeter Server"
    program = folder / "tokenmeter-server.exe"
    notices = folder
    pattern = "*.exe"
    admin = ()

    def attempt(self, package):
        """The exit code, and the reason that a silent installer prints."""
        done = subprocess.run([package, "/S"], stdout=subprocess.PIPE, text=True, timeout=600)
        print(f"Installer: exit code {done.returncode} {done.stdout}")
        return done.returncode, done.stdout

    def install(self, package):
        code, reason = self.attempt(package)
        expect(code == 0, f"The installation failed: {reason}")

    def refuse(self, package):
        """A folder that another account made before is not used."""
        self.data.mkdir()
        run("icacls", self.data, "/setowner", "*S-1-5-19")
        code, reason = self.attempt(package)
        expect(code == 2 and "belongs to another user" in reason, "The installer used a foreign folder")
        expect(not self.registered() and not self.program.exists(), "The refused installation left something")
        run("icacls", self.data, "/setowner", "*S-1-5-32-544")
        self.data.rmdir()

    def registered(self):
        return subprocess.run(["sc", "query", self.name], capture_output=True, timeout=60).returncode == 0

    def running(self):
        return "RUNNING" in text("sc", "query", self.name)

    def check(self):
        settings = text("sc", "qc", self.name)
        expect("DEMAND_START" in settings, f"It starts by itself: {settings}")
        expect(f"NT SERVICE\\{self.name}" in settings, f"Another account: {settings}")

    def check_access(self):
        script = (f"[IO.Directory]::GetAccessControl('{self.data}').Access | ForEach-Object {{ "
                  "$_.IdentityReference.Translate([Security.Principal.SecurityIdentifier]).Value }; "
                  f"([Security.Principal.NTAccount]'NT SERVICE\\{self.name}')"
                  ".Translate([Security.Principal.SecurityIdentifier]).Value")
        *allowed, service = text("powershell", "-NoProfile", "-Command", script).split()
        expect(set(allowed) == {"S-1-5-32-544", "S-1-5-18", service}, f"Others have access: {allowed}")

    def start(self):
        run("powershell", "-NoProfile", "-Command", f"Set-Service {self.name} -StartupType Automatic")
        run("net", "start", self.name)

    def stop(self):
        run("net", "stop", self.name)

    def remove(self):
        run(self.folder / "uninstall.exe", "/S")
        # The uninstaller continues in a copy of itself after this returns.
        wait("the removal", lambda: not self.registered() and not self.folder.exists())
        expect((self.data / "people.json").is_file(), "The data did not survive")
        shutil.rmtree(self.data)


class Debian:
    name = "tokenmeter-server"
    data = Path("/var/lib/tokenmeter-server")
    program = Path("/usr/bin/tokenmeter-server")
    notices = Path("/usr/share/doc/tokenmeter-server")
    pattern = "*.deb"
    admin = ("sudo",)

    def install(self, package):
        run("sudo", "apt-get", "install", "-y", "--reinstall", package.resolve())

    def refuse(self, package):
        """Only root can create a folder there."""

    def state(self, question):
        return subprocess.run(["systemctl", question, self.name], capture_output=True, text=True,
                              timeout=60).stdout.strip()

    def registered(self):
        return self.state("is-enabled") in ("enabled", "disabled")

    def running(self):
        return self.state("is-active") == "active"

    def check(self):
        expect(self.state("is-enabled") == "disabled", "It starts by itself")
        run("systemd-analyze", "verify", "/usr/lib/systemd/system/tokenmeter-server.service")

    def check_access(self):
        found = text("sudo", "stat", "-c", "%U %G %a", self.data).split()
        expect(found == [self.name, self.name, "700"], f"Unexpected access: {found}")
        # Commands with sudo must leave files that the service can read.
        others = text("sudo", "find", self.data, "!", "-user", self.name)
        expect(not others, f"Files of another account: {others}")

    def start(self):
        run("sudo", "systemctl", "enable", "--now", self.name)
        process = text("systemctl", "show", "-p", "MainPID", "--value", self.name).strip()
        expect(text("stat", "-c", "%U", f"/proc/{process}").strip() == self.name, "Another account")

    def stop(self):
        run("sudo", "systemctl", "stop", self.name)

    def remove(self):
        run("sudo", "apt-get", "remove", "-y", self.name)
        expect(not self.registered() and not self.program.exists(), "The server is left")
        run("sudo", "test", "-f", self.data / "people.json")
        run("sudo", "apt-get", "purge", "-y", self.name)
        expect(subprocess.run(["sudo", "test", "-e", self.data], timeout=60).returncode == 1, "The data is left")


class Models(http.server.BaseHTTPRequestHandler):
    """Answers like Ollama."""

    def do_POST(self):
        self.rfile.read(int(self.headers["Content-Length"]))
        body = b'{"model":"synthetic:8b","done":true,"prompt_eval_count":30,"eval_count":12}'
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *_):
        pass


def ask(code, path):
    """One request of a client that accepts only the certificate in its code."""
    _, _, _, fingerprint, key = code.split("/")
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
    context.check_hostname, context.verify_mode = False, ssl.CERT_NONE
    connection = http.client.HTTPSConnection("127.0.0.1", PORT, context=context, timeout=20)
    connection.connect()
    try:
        certificate = connection.sock.getpeercert(True)
        expect(hashlib.sha256(certificate).hexdigest() == fingerprint, "Another certificate")
        connection.request("GET", path, headers={"Authorization": f"Bearer {key}"})
        response = connection.getresponse()
        return response.status, response.read().decode()
    finally:
        connection.close()


def answers(code, name):
    def attempt():
        try:
            status, body = ask(code, "/v1/person")
        except OSError:
            return False
        return status == 200 and json.loads(body)["name"] == name
    wait(f"the answer to {name}", attempt)


def listens(port):
    with socket.socket() as probe:
        probe.settimeout(2)
        return probe.connect_ex(("127.0.0.1", port)) == 0


def main():
    if os.environ.get("RUNNER_ENVIRONMENT") != "github-hosted":
        sys.exit("This installs and removes a service. It runs only on a disposable CI machine.")
    system = Windows() if os.name == "nt" else Debian()
    release = Path("target") / os.environ["TARGET"] / "release"
    package, = (release / "bundle/server").glob(system.pattern)

    def server(command, *arguments):
        return text(*system.admin, system.program, command, system.data, *arguments)

    def code(*arguments):
        return next(line for line in server("add", *arguments).splitlines()
                    if line.startswith("tokenmeter://"))

    def reported(reader):
        day = time.strftime("%Y-%m-%d", time.gmtime(time.time() - 86400))
        status, body = ask(reader, f"/v1/reports?from={day}")
        expect(status == 200, f"No reports: {status}")
        rows = [(report["name"], row["counts"]) for report in map(json.loads, body.splitlines())
                for row in report["rows"]]
        return [(name, counts["requests"], counts["input"]["known"], counts["output"]["known"])
                for name, counts in rows]

    system.refuse(package)
    system.install(package)
    expect(sha256(system.program) == sha256(release / system.program.name), "Another program is installed")
    for notice in NOTICES:
        expect(sha256(system.notices / notice.name) == sha256(notice), f"Another notice: {notice.name}")
    system.check()
    system.check_access()
    expect(not system.running() and not listens(PORT), "It runs before anyone has set it up")

    server("setup", "--address", "127.0.0.1", "--listen", "127.0.0.1")
    dana = code("Dana Example")
    system.start()
    answers(dana, "Dana Example")
    # The running service sees what the administrator changes.
    kim = code("Kim Example", "--reader")
    answers(kim, "Kim Example")
    expect(reported(kim) == [], "Reports out of nowhere")

    upstream = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Models)
    threading.Thread(target=upstream.serve_forever, daemon=True).start()
    server("models", "--provider", "ollama", "--unprotected", "--listen", "127.0.0.1",
           "--model-port", str(upstream.server_port))
    key = next(line for line in server("add", "Dana Example", "--models").splitlines() if len(line) == 64)
    system.stop()
    system.start()
    wait("the gateway", lambda: listens(MODELS_PORT))
    request = urllib.request.Request(f"http://127.0.0.1:{MODELS_PORT}/api/chat", b"{}",
                                     {"Authorization": f"Bearer {key}"})
    with urllib.request.urlopen(request, timeout=20) as response:
        expect(response.status == 200, "No answer from the models")
    # At once, so the count is saved only if the service stops in the right way.
    system.stop()
    expect(not listens(PORT), "It still listens")
    system.start()
    answers(kim, "Kim Example")
    expected = [("Dana Example", 1, 30, 12)]
    expect(reported(kim) == expected, f"Unexpected counts: {reported(kim)}")

    system.install(package)
    expect(system.running(), "The update did not start the server again")
    answers(dana, "Dana Example")
    expect(reported(kim) == expected, "The update lost counts")
    system.check_access()
    system.remove()
    expect(not listens(PORT), "It still listens")

    digest = sha256(package)
    shutil.copy2(package, OUTPUT / package.name)
    with (OUTPUT / "SHA256SUMS").open("a", encoding="ascii") as file:
        file.write(f"{digest}  {package.name}\n")
    with (OUTPUT / "build-evidence.txt").open("a", encoding="utf-8") as file:
        for line in (f"{package.name}: {package.stat().st_size} bytes, SHA-256 {digest}",
                     "Installed the server, set it up, used it as a service, updated and removed it."):
            print(line)
            print(line, file=file)


if __name__ == "__main__":
    try:
        main()
    except subprocess.CalledProcessError as error:
        # All of it is made up, so the log may show it.
        print(error.stdout, error.stderr, sep="\n")
        if os.name != "nt":
            subprocess.run(["sudo", "journalctl", "--no-pager", "-n", "40", "-u", Debian.name], timeout=60)
        raise
