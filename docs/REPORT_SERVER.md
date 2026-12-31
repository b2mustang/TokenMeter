# Report server

`tokenmeter-server` collects [company reports](COMPANY_REPORTS.md) in a company's own network. Compared with a shared folder:

- Every person has an own key, so nobody can report under another name.
- Only people with the reader right see the reports of others.
- The desktops do not need access to a folder.

It is a separate program without a window. The desktop app never accepts connections from the network. Use the server only inside your network, not on the internet.

The same program can also count what people use on the company's own Ollama or LM Studio. See [Shared model server](MODEL_SERVER.md).

## Set it up

There are packages for Windows x64 and for Ubuntu 22.04 or later (x64). None is published yet, so build it as described in [Development](DEVELOPMENT.md#package-of-the-server). The packages are not signed.

After the installation the server does not run, and nothing in the firewall is changed. Set it up on purpose:

### Windows

1. Run `TokenMeter-Server_0.1.0_x64-setup.exe`. It needs an administrator. With `/S` it shows no window. Exit code 2 then means that it failed, and the reason is in its standard output.
2. Open PowerShell as administrator and set the server up. The address is the name or IP address by which the other computers reach this one:

   ```powershell
   cd "C:\Program Files\TokenMeter Server"
   .\tokenmeter-server setup "C:\ProgramData\TokenMeter Server" --address reports.example.internal
   ```

3. Add the people. The program shows each connection code once:

   ```powershell
   .\tokenmeter-server add "C:\ProgramData\TokenMeter Server" "Dana Example"
   .\tokenmeter-server add "C:\ProgramData\TokenMeter Server" "Kim Example" --reader
   ```

4. Start the service, now and with the computer:

   ```powershell
   Set-Service TokenMeterServer -StartupType Automatic
   Start-Service TokenMeterServer
   ```

5. Allow connections from your network:

   ```powershell
   New-NetFirewallRule -DisplayName "TokenMeter Server" -Direction Inbound -Protocol TCP -LocalPort 47800 -Profile Domain,Private
   ```

### Linux

```sh
sudo apt install ./tokenmeter-server_0.1.0_amd64.deb
sudo tokenmeter-server setup /var/lib/tokenmeter-server --address reports.example.internal
sudo tokenmeter-server add /var/lib/tokenmeter-server "Dana Example"
sudo tokenmeter-server add /var/lib/tokenmeter-server "Kim Example" --reader
sudo systemctl enable --now tokenmeter-server
```

Then allow incoming TCP connections to port 47800 from your network.

### On every system

- `--port` and `--listen` in `setup` choose another port and the address to listen on.
- Give each code to its person in a protected way. They enter it in TokenMeter under **Settings**, **Company reports**, and choose **Start reporting**. People with `--reader` then have a **Company** page.
- If the service does not start, run `tokenmeter-server run <folder>` as administrator to see the reason. On Linux, `journalctl -u tokenmeter-server` also shows it.
- On other systems, such as macOS, build the program with `cargo build --release --locked -p tokenmeter-server` and let the system start `tokenmeter-server run <folder>`.

### Update and remove

To update, install the new package. A running server stops for a moment and starts again. Removing the package keeps the names, keys and reports in the server's folder. Delete the folder yourself if you no longer need it. On Linux, `sudo apt purge tokenmeter-server` deletes it too.

## Manage people

| Command | Effect |
| --- | --- |
| `add <folder> <person>` | Gives access. For a person who already has access, it replaces the code and the reader right. |
| `remove <folder> <person>` | Takes every access away at once. The reports stay. |
| `list <folder>` | Shows who has access to what. |

All of them work while the server runs. A person who is added again under the same name continues their old reports, so nothing counts twice.

One code works on several computers of the same person, up to 20.

## How it is protected

- Every connection uses TLS 1.3. There is no unprotected mode.
- The server makes its own certificate. The code has its fingerprint, and TokenMeter accepts no other certificate. You need no certificate authority. The fingerprint is checked before the key is sent.
- The key is a random number of 256 bits. TokenMeter keeps it in the credential store of the system. The server keeps only a digest of it.
- The server replaces the name and the time in a report with its own. It keeps the reports of each key apart.
- Reports are checked as strictly as files in a shared folder. The size of a report, the reports of a person, the connections and the time for each are limited.
- The server keeps no log of names, addresses or requests.
- As a service it has an own account with few rights: `NT SERVICE\TokenMeterServer` on Windows, `tokenmeter-server` on Linux. Only this account and administrators can open its folder. On Linux the service also cannot change the rest of the system or read home folders.

What this does not do:

- A person with a code can still report wrong numbers under their own name.
- Whoever has a code can use it. If one is lost, run `add` for this person again.
- Whoever can read the server's folder can read every report and pose as the server. Protect it and its backups. If it was exposed, set up a new server and hand out new codes.

## The folder

| File | Content |
| --- | --- |
| `server.json` | Address in the codes, address to listen on and settings of a shared model server |
| `certificate.der`, `private-key.der` | The identity of the server |
| `people.json` | Names, rights and digests of the keys |
| `reports/` | One file per installation, and one per person who used a shared model server, in the [format of a shared folder](COMPANY_REPORTS.md#file-format) |

A TokenMeter on the same computer can also open `reports/` as a shared folder. To delete reports, stop the server and delete their files.

## Requests

For other programs. All need `Authorization: Bearer <key>`, and the client has to check the certificate's fingerprint.

| Request | Answer |
| --- | --- |
| `GET /v1/person` | The name and right that belong to the key |
| `PUT /v1/report` | Replaces the report of this installation. The body is a report. |
| `GET /v1/reports?from=2026-12-31` | For readers: one report in each line from this day on, or `null` for a damaged file |

## What has been checked

Automated tests run the server and TokenMeter over TLS on one computer, with made-up reports: a foreign name, another certificate, missing, replaced and removed keys, a person without the reader right, a connection without TLS, too many computers and the command line.

On GitHub's Windows and Ubuntu machines, each build also installs the package, sets the server up, uses it as a service, updates it and removes it.

Not checked yet: use between several real computers, many people at once, and other versions of Windows and Linux.
