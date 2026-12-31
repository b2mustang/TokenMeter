# Shared model server

If several people use the company's own Ollama or LM Studio, `tokenmeter-server` can stand in front of it and count who uses how many tokens on which model. Each person has a personal key. Their tools need no TokenMeter. This is [FR-15](PRD.md#functional-requirements).

It is an optional part of the [report server](REPORT_SERVER.md), so set that up first. The counts appear on the same **Company** page. Use it only inside your network, not on the internet.

## Set it up

1. Run `tokenmeter-server` on the same computer as Ollama or LM Studio.
2. Let Ollama or LM Studio accept connections only from this computer. Otherwise people can use it without being counted. In Ollama, remove `OLLAMA_HOST` or set it to `127.0.0.1`. In LM Studio, turn off serving on the local network.
3. Get a certificate and its private key as PEM files for the name of this computer. The other computers have to trust it, so it usually comes from the company's own certificate authority. Only administrators and the server's account may read the private key. The simplest place is the server's folder. On Linux, a service cannot read files in home folders, and `sudo chown tokenmeter-server` gives it the key.
4. Turn it on. Replace the folder and the files with yours:

   ```sh
   sudo tokenmeter-server models /var/lib/tokenmeter-server --provider ollama --certificate /etc/ssl/models.pem --key /etc/ssl/models-key.pem
   ```

   For LM Studio use `--provider lmstudio`. The command shows the address for the tools.
5. Allow incoming TCP connections to port 47801 from your network. `--port` and `--listen` choose another port and the address to listen on. `--model-port` is needed if Ollama does not use port 11434, or LM Studio not port 1234.
6. Restart the server: `Restart-Service TokenMeterServer` on Windows, `sudo systemctl restart tokenmeter-server` on Linux.
7. Give each person a key. It is shown once:

   ```sh
   sudo tokenmeter-server add /var/lib/tokenmeter-server "Dana Example" --models
   ```

`tokenmeter-server models <folder> --off` turns it off after the next start.

### Without a certificate

`--unprotected` instead of the certificate sends everything through the network as it is. Anyone who can listen there can read keys, prompts and replies. Use it only where the network itself is protected, for example by a VPN between all computers.

## Use it

Replace `HOST` and `KEY`:

- A tool with an API key field: `https://HOST:47801/v1` as the base URL and the key as the API key.
- A tool that only takes a base URL: `https://HOST:47801/KEY/v1`. The key can then end up in the settings or logs of that tool, so prefer the first way.
- Your own request:

  ```sh
  curl https://HOST:47801/api/chat -H "Authorization: Bearer KEY" -d '{"model": "MODEL", "messages": [{"role": "user", "content": "Hello"}]}'
  ```

People can use and list models. Everything else, such as downloading or deleting a model, is refused and stays with the administrator.

## What is counted

For each person, day (UTC) and model: requests and tokens, as Ollama or LM Studio reports them.

- **Unknown counts:** if a tool streams through `/v1/chat/completions` or `/v1/completions`, it has to send `"stream_options": {"include_usage": true}`. Otherwise the tokens are shown as unknown.
- **Embeddings** are passed on but not counted.
- **Counted twice:** if Claude Code or Codex uses the shared model server, and TokenMeter on that computer also reports, the same tokens appear once from each. The source in the table tells them apart.
- Counts are saved every 5 seconds and when the program is stopped. A crash can lose the last 5 seconds.
- Days older than 400 days are removed.

## Manage people

| Command | Effect |
| --- | --- |
| `add <folder> <person> --models` | Gives a key for the model server. An earlier key stops working. |
| `remove <folder> <person>` | Takes every access of this person away at once. Their counts stay. |
| `list <folder>` | Shows who has access to what. |

The key for the model server and the connection code for reports are different and do not replace each other. A person can have one or both. Under the same name, both count for the same person.

## How it is protected

- TLS 1.3 with your certificate, unless you chose `--unprotected`.
- The key is a random number of 256 bits. The server keeps only a digest of it and removes the key from a request before it passes the request on.
- Prompts and replies pass through unchanged. They are not stored or logged, and neither are addresses.
- Requests go only to the one port on this computer.
- A request can have up to 64 MiB, and 256 requests can run at the same time. There is no limit for each person.

After the certificate is renewed, restart the server.

## What has been checked

Automated tests run the program with a made-up model server on one computer: two people, a test certificate authority, wrong, replaced and removed keys, refused commands, a restart, a damaged file and a stop of the program.

On 2026-12-31, with the owner's consent, one made-up prompt went through the built program to a real Ollama on Windows x64, over TLS and without streaming. The report had the same input and output counts as Ollama's answer. A wrong key and a delete command were refused, and the server's files had no prompt, reply or key.

Not checked yet: LM Studio, real tools, use between several computers, and many people at once.
