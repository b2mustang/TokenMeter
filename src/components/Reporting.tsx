import { useState, type FormEvent } from 'react';
import { chooseReportFolder, forgetReportFolder, setReporting, type Reporting as ReportingData } from '../lib/desktop';
import { ago } from '../lib/format';

type Act = (work: () => Promise<unknown>) => Promise<void>;

function status({ writtenMs, failing }: ReportingData): string {
  if (failing) return 'The last report could not be saved. TokenMeter tries again every 15 minutes, and nothing is lost.';
  return writtenMs === null ? 'The first report is on its way.' : `The last report was saved ${ago(writtenMs)}.`;
}

/** The part of the settings for a company with its own network. */
export function Reporting({ reporting, working, act }: { reporting: ReportingData; working: boolean; act: Act }) {
  const [name, setName] = useState(reporting.name);
  const [includeTasks, setIncludeTasks] = useState(reporting.includeTasks);
  const { enabled } = reporting;

  function save(event: FormEvent) {
    event.preventDefault();
    void act(() => setReporting(true, name.trim(), includeTasks));
  }

  function changeTasks(include: boolean) {
    setIncludeTasks(include);
    // Like the other boxes in the settings, this applies at once.
    if (enabled) void act(() => setReporting(true, reporting.name, include));
  }

  return <section className="card" aria-labelledby="settings-company">
    <h2 id="settings-company">Company reports</h2>
    <p>In a company with its own network, each TokenMeter can save its token counts in a shared folder. Every TokenMeter that uses the folder can then show them by person and model.</p>
    {reporting.folder === null
      ? <div className="actions spaced"><button type="button" disabled={working} onClick={() => void act(chooseReportFolder)}>Choose shared folder…</button></div>
      : <>
        <p className="folder">Shared folder: <code>{reporting.folder}</code></p>
        <form className="field" onSubmit={save}>
          <label>Your name in the reports<input required maxLength={80} pattern=".*\S.*" title="A name of up to 80 characters" value={name} onChange={e => setName(e.target.value)} /></label>
          <button type="submit" disabled={working}>{enabled ? 'Save changes' : 'Start reporting'}</button>
        </form>
        <label className="check"><input type="checkbox" checked={includeTasks} onChange={e => changeTasks(e.target.checked)} /> Also report the names of my tasks</label>
        <p className="note">A report has this name and, for each day from now on, your models, requests, tokens and API estimates. It has no prompts, replies, file names or accounts. Everyone who can open the folder can read it.</p>
        {enabled
          ? <p className={reporting.failing ? 'banner warning' : 'note'} role="status">{reporting.failing && <span aria-hidden="true">!</span>} Reporting as {reporting.name}. {status(reporting)}</p>
          : <p className="note">Reporting is off. You can still read the reports of others under Company.</p>}
        <div className="actions spaced">
          {enabled
            ? <button type="button" className="quiet" disabled={working} onClick={() => void act(() => setReporting(false, reporting.name, reporting.includeTasks))}>Stop reporting</button>
            : <>
              <button type="button" className="quiet" disabled={working} onClick={() => void act(chooseReportFolder)}>Choose another folder…</button>
              <button type="button" className="quiet" disabled={working} onClick={() => void act(forgetReportFolder)}>Stop using this folder</button>
            </>}
        </div>
        {enabled && <p className="note">Stop reporting before you choose another folder. Reports that are already in a folder stay there.</p>}
      </>}
  </section>;
}
