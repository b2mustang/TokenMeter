# Report server

`tokenmeter-server` collects [company reports](COMPANY_REPORTS.md) in a company's own network. Compared with a shared folder:

- Every person has an own key, so nobody can report under another name.
- Only people with the reader right see the reports of others.
- The desktops do not need access to a folder.

It is a separate program without a window. The desktop app never accepts connections from the network. Use the server only inside your network, not on the internet.

The same program can also count what people use on the company's own Ollama or LM Studio. See [Shared model server](MODEL_SERVER.md).

## Set it up

There is no package yet. Build the program on the system on which it will run, as described in [Development](DEVELOPMENT.md):

```sh
cargo build --release --locked -p tokenmeter-server
```

1. Set up a server in a new folder. The address is the name or IP address by which the other computers reach this one:

   ```sh
   tokenmeter-server setup /srv/tokenmeter --address reports.example.internal
   ```

2. On Windows, first create the folder and let only administrators and the server's account open it. On Linux and macOS the program does this itself.
3. Allow incoming TCP connections to port 47800 from your network. `--port` and `--listen` choose another port and the address to listen on.
4. Start it, and let your system start it with the computer:

   ```sh
   tokenmeter-server run /srv/tokenmeter
   ```

5. Add each person. The program shows a connection code once:

   ```sh
   tokenmeter-server add /srv/tokenmeter "Dana Example"
   tokenmeter-server add /srv/tokenmeter "Kim Example" --reader
   ```

6. Give each code to its person in a protected way. They enter it in TokenMeter under **Settings**, **Company reports**, and choose **Start reporting**.

People with `--reader` then have a **Company** page.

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

Not checked yet: use between several real computers, many people at once, and running as a service of each system.
