# User guide

TokenMeter shows how many tokens your AI tools use, how much of an allowance is left, and what the electricity on this computer costs. Everything stays on your computer unless you turn on [company reports](#company-reports).

There is no release yet. To try it, build it as described in [Development](DEVELOPMENT.md). [What works where](COVERAGE_AND_SECURITY.md#what-works-where) lists what has been checked on each system.

## First steps

1. Start TokenMeter and choose **Sources**. Every source is off, and nothing is read or stored yet.
2. Choose **Turn on** for each tool that you want to measure. Each source says what it reads.
3. Choose **Overview**. The first import of old logs can take a while, and the numbers grow until it is done.

TokenMeter needs the credential store of your system: Windows Credential Manager, the macOS Keychain or a Secret Service such as GNOME Keyring on Linux. It keeps one key there and collects nothing without it.

## Sources

| Source | What you have to do |
| --- | --- |
| Claude Code | Turn it on. TokenMeter reads the session logs in the folder of Claude Code. |
| Claude Code allowance | Turn it on, then add the command it shows to Claude Code. See below. |
| Codex | Turn it on. TokenMeter reads the session logs in the folder of Codex, also compressed ones. |
| Codex allowance | Turn it on. Codex has to be installed and signed in with a ChatGPT account. |
| Ollama, LM Studio | Turn it on, then point your client at the gateway. See below. |
| Power sensors | Turn it on. Windows and Linux can measure NVIDIA graphics cards. Linux can also measure some AMD graphics chips and processors. TokenMeter cannot measure power on macOS. |

If Claude Code or Codex use another folder, set `CLAUDE_CONFIG_DIR` or `CODEX_HOME` as you do for the tool, and start TokenMeter again.

### Claude Code allowance

Claude Code passes its 5-hour and 7-day allowance to a status line command. TokenMeter shows the command for your installation. Add it to your [Claude Code settings](https://code.claude.com/docs/en/statusline):

```json
{
  "statusLine": {
    "type": "command",
    "command": "PASTE THE COMMAND HERE"
  }
}
```

- This replaces a status line that you already use. Keep a copy of the old setting.
- The command is written for Bash, Zsh and Git Bash.
- The first reading arrives with your next message in Claude Code. A reading ages while Claude Code is closed, and TokenMeter then marks it as out of date.
- The percentage can be 1 point lower than the one that `/usage` shows, so an alert can come slightly late.
- To stop, remove the setting and turn the source off.

### Ollama and LM Studio

The gateway sits in front of the local server. Only requests that go through it are counted. The app of Ollama or LM Studio does not use it.

Copy the **Gateway address** and the **Access token** from the source. Replace `PORT` and `TOKEN` with them:

- A client with an API key field: use `http://127.0.0.1:PORT/v1` as the base URL and the token as the API key.
- A client that only takes a base URL: use `http://127.0.0.1:PORT/TOKEN/v1`. The token can then end up in the settings or logs of that client, so prefer the first way.
- Your own request:

  ```sh
  curl http://127.0.0.1:PORT/api/chat -H "Authorization: Bearer TOKEN" -d '{"model": "MODEL", "messages": [{"role": "user", "content": "Hello"}]}'
  ```

If a client streams through `/v1/chat/completions` or `/v1/completions`, let it send `"stream_options": {"include_usage": true}`. Without it the server reports no tokens, and TokenMeter shows them as unknown.

## Reading the numbers

- A dash means that nobody reported the value. It is never counted as zero.
- **Input** includes tokens read from or written to a cache, and **Output** includes reasoning.
- **The same tokens at API prices** is what your requests would cost at the public list prices. It is not your bill.
- **Electricity on this computer** needs a power sensor and your price under **Rates**. It covers everything that used the component, not only AI work.
- **Electricity of cloud models** stays unavailable until you enter your own assumption under **Rates**. TokenMeter includes no figures, because nobody outside the provider can measure them.
- These amounts answer different questions, so TokenMeter does not add them up.

Gaps, such as lines that could not be read, are listed with each source under **Sources**.

## Tasks

Under **Tasks** you can measure how many tokens a piece of work takes.

1. Enter a name and choose **Start task**. TokenMeter shows the running task on every page.
2. Do the work.
3. Choose **Stop task**.

Each task then shows its tokens, requests, models, running time and estimated API price, and the electricity if power sensors are on. **Export CSV** and **Export JSON** save all tasks in your Downloads folder.

- A task counts everything that TokenMeter records on this computer between start and stop. Other AI work at the same time is included.
- Only one task runs at a time. Starting another one stops it.
- To go on with an earlier task, choose **Continue this task** or enter its name again. The time in between does not count.
- A task keeps running while TokenMeter is closed. Usage from logs is still counted afterwards. Ollama, LM Studio and power sensors are measured only while TokenMeter runs.
- A request belongs to the task that runs when its answer ends. If you stop a task in the middle of an answer, that request is left out.
- Deleting a task leaves the recorded usage alone. Deleting the history of a source also removes it from your tasks.

## Company reports

In a company with its own network, TokenMeter can report your token counts to a shared folder or a [report server](REPORT_SERVER.md), and show the counts of everyone who does the same. It is off until you turn it on.

1. Under **Settings**, choose **Choose shared folder…** and enter your name as it should appear. Or paste the connection code that you got from the administrator of the server, and choose **Connect**.
2. Tick **Also report the names of my tasks** only if others may see them.
3. Choose **Start reporting**.
4. Open **Company** to see tokens by person, model and task. With a server, only people with the reader right have this page.

You can also read the reports without reporting yourself. [Company reports](COMPANY_REPORTS.md) lists what a report contains, who can read it and how to set up the folder.

A company can also count the use of its own Ollama or LM Studio, without TokenMeter on each computer. See [Shared model server](MODEL_SERVER.md).

## Background and alerts

Under **Settings** you can keep TokenMeter collecting after you close the window. On Windows and macOS its icon then stays in the taskbar or menu bar, and **Quit TokenMeter** is in its menu. On Linux, start TokenMeter again to see the window. To quit there, turn the setting off and close the window.

You can also choose a level at which TokenMeter alerts you. Each allowance window alerts once until it resets.

## Your data

**Export CSV** and **Export JSON** save the chosen period in your Downloads folder, by day or, for 12 months, by month. Older records stay in the database, but the window and the exports do not reach them yet. TokenMeter deletes nothing on its own. **Delete history** under **Sources** removes what was recorded from one source and leaves the logs of the tool alone.

| System | Folder |
| --- | --- |
| Windows | `%LOCALAPPDATA%\com.b2mustang.tokenmeter\data` |
| macOS | `~/Library/Application Support/com.b2mustang.tokenmeter/data` |
| Linux | `~/.local/share/com.b2mustang.tokenmeter/data` |

Back up `tokenmeter.sqlite` and `profile.json` together while TokenMeter is closed. One without the other is refused.

Removing the application keeps this folder. To remove everything, also delete the folder and the entry for `com.b2mustang.tokenmeter` in your credential store. Remove the status line command from Claude Code first.

## If something does not work

| You see | What to do |
| --- | --- |
| **No logs found** | Use the tool once, or check its folder as described above. |
| **Codex not found** | Install Codex, or add its folder to your `PATH`, and start TokenMeter again. |
| **Not available** | Sign in to Codex with a ChatGPT account or update it. For power sensors, this computer has none that TokenMeter can read. |
| A message about the credential store | Unlock it, then choose **Refresh**. If the key was deleted, your history stays readable, and new data cannot be added to it. |
| A gateway that counts nothing | Check that your client uses the gateway address and the token. Refused requests are listed with the source. |
| No notification | Choose **Send a test notification** under **Settings**, then check the notification settings of your system. |
