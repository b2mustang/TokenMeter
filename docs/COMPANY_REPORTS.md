# Company reports

For a company or another organization with its own network: who used how many tokens, and on which models. No cloud service is involved. This is [FR-14](PRD.md#functional-requirements).

There are two ways to collect the reports. Both use the same reports and show the same page:

| | Shared folder | [Report server](REPORT_SERVER.md) |
| --- | --- | --- |
| Needs | A folder that everyone can reach, such as a Windows share | A computer that runs a small program |
| Names | Each person enters their own | The administrator assigns them, with a personal key |
| Who sees the reports | Everyone who can open the folder | Only people with the reader right |

If people share the company's own Ollama or LM Studio, the report server can also count there. See [Shared model server](MODEL_SERVER.md).

This page describes the shared folder and everything that both ways have in common.

## Set up a shared folder

1. Create a folder that the reporting computers can reach.
2. Decide who may open it. See [Access to the folder](#access-to-the-folder).
3. On each computer, open **Settings** in TokenMeter and choose **Choose shared folder…** under **Company reports**.
4. Enter the person's name, or a staff number if names should not appear. Then choose **Start reporting**.

To see the reports, choose the same folder in any TokenMeter. A **Company** page then appears. Reading does not need reporting to be on.

The page shows requests, tokens and an estimate at API prices for each person, model and, if reported, task. **Export CSV** and **Export JSON** save the same by day.

## What is reported

| Reported | Never reported |
| --- | --- |
| The name entered in Settings, or assigned on the server | Account names and email addresses |
| Day, tool and model | Time of day |
| Requests, tokens of each kind, API estimate | Prompts and replies |
| Names of tasks, only if the person ticks the box | Files, folders, projects and computer names |

- Reporting is off until someone turns it on. It covers only the time in which it is on. Earlier usage is never sent.
- TokenMeter writes the report when it starts, every 15 minutes and after **Refresh**. The interval is provisional.
- **Stop reporting** writes a last report. Reports that are already in the folder stay there.
- A new folder or server gets a new report without anything from the old one.
- A report covers up to 400 days and 20,000 rows. The oldest rows leave first.
- Someone who deletes recorded history in TokenMeter also removes it from the next report.
- Requests without a recorded time are left out.

## Access to the folder

TokenMeter adds no protection of its own. The folder's permissions decide everything:

- Whoever can read the folder can read every report in it.
- Whoever can write to the folder can change, delete or invent reports. TokenMeter checks the form of a report, not whether it is true. Do not use the numbers as proof against a person.
- Each installation needs permission to create files and to rename and replace its own file. It does not need to list the folder or read the files of others.

Recording how employees use tools can need their consent, a works council or a notice. That depends on the country and the company.

## Counting

- Every installation has one file. It is replaced as a whole, so nothing counts twice, and a lost connection never leaves half a report.
- Files of several computers with the same name are added up. Upper and lower case make no difference.
- Days are in UTC, so that computers in different time zones fit together.
- A file that is damaged, larger than 16 MiB, or from an unknown version is left out, and the page says how many there are. At most 5,000 files and 1,000,000 rows are read.
- A copy under another name is ignored or left out. This includes the copies that synchronized folders make in a conflict.

## What has been checked

- Automated tests on Windows, Linux and macOS use made-up reports in a local folder: two installations with one name, replacement, damaged and forged files, copies, links, a folder that disappears and comes back, and the times before, between and after reporting. They search a report for prompt, path and identifier markers.
- On Windows, a separate test copy opened the real folder dialog on 2026-12-31. Closing it changed nothing. After a choice, the report was written and shown.
- Not checked yet: a real network share, several people, large companies, and the folder dialog on Linux and macOS.

## File format

One file per installation, named `tokenmeter-report-<id>.json`:

```json
{
  "format": "tokenmeter-report",
  "version": 1,
  "id": "6f0c0f4e-7d5e-4c1b-9d7a-1f2e3d4c5b6a",
  "origin": "computer",
  "name": "Dana Example",
  "reportedAtMs": 1767182400000,
  "rows": [
    {
      "day": "2025-12-31",
      "source": "claudeHistory",
      "model": "synthetic-model",
      "task": null,
      "counts": {
        "requests": 2,
        "incomplete": 0,
        "excluded": 0,
        "input": { "known": 200, "unknownRequests": 0 },
        "output": { "known": 30, "unknownRequests": 0 },
        "cacheRead": { "known": 120, "unknownRequests": 0 },
        "cacheWrite": { "known": 80, "unknownRequests": 0 },
        "reasoning": { "known": null, "unknownRequests": 2 },
        "total": { "known": 230, "unknownRequests": 0 },
        "listCost": { "nanoUsd": null, "priced": 0, "atLeast": 0, "unpriced": 2 }
      }
    }
  ]
}
```

- `id` is a random number that is used for nothing else.
- `origin` is `computer`, or `modelServer` for counts of the company's gateway in front of a shared model server.
- `source` is `claudeHistory`, `codexHistory`, `ollama` or `lmStudio`.
- `known` is `null` if no request reported that count. That is not zero. `unknownRequests` says how many did not report it.
- `input` includes `cacheRead` and `cacheWrite`, and `output` includes `reasoning`.
- `listCost` is an estimate at published API list prices in billionths of a US dollar, not a bill. It is `null` for models that ran on the company's own computers.
- A reader refuses a file with an unknown field or value.
