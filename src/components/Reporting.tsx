import { useState, type FormEvent } from 'react';
import { chooseReportFolder, forgetReportTarget, setReporting, setReportServer, type Reporting as ReportingData } from '../lib/desktop';
import { ago, problemText } from '../lib/format';

type Act = (work: () => Promise<unknown>) => Promise<void>;

function status({ writtenMs, problem }: ReportingData): string {
  if (problem) return `The last report did not arrive. ${problemText[problem]} Nothing is lost, and TokenMeter tries again every 15 minutes.`;
  return writtenMs === null ? 'The first report is on its way.' : `The last report was saved ${ago(writtenMs)}.`;
}

function CodeForm({ label, working, act }: { label: string; working: boolean; act: Act }) {
  const [code, setCode] = useState('');

  function connect(event: FormEvent) {
    event.preventDefault();
    // The code has a personal key, so it does not stay in the window.
    setCode('');
    void act(() => setReportServer(code.trim()));
  }

  return <form className="field" onSubmit={connect}>
    <label>{label}<input required type="password" autoComplete="off" spellCheck={false} value={code} onChange={e => setCode(e.target.value)} /></label>
    <button type="submit" disabled={working}>Connect</button>
  </form>;
}

/** The part of the settings for a company with its own network. */
export function Reporting({ reporting, working, act }: { reporting: ReportingData; working: boolean; act: Act }) {
  const [name, setName] = useState(reporting.name);
  const [includeTasks, setIncludeTasks] = useState(reporting.includeTasks);
  const { enabled, folder, server, problem } = reporting;

  function save(event: FormEvent) {
    event.preventDefault();
    void act(() => setReporting(true, name.trim(), includeTasks));
  }

  function changeTasks(include: boolean) {
    setIncludeTasks(include);
    // Like the other boxes in the settings, this applies at once.
    if (enabled) void act(() => setReporting(true, reporting.name, include));
  }

  const choose = (text: string) => <button type="button" className="quiet" disabled={working} onClick={() => void act(chooseReportFolder)}>{text}</button>;
  return <section className="card" aria-labelledby="settings-company">
    <h2 id="settings-company">Company reports</h2>
    <p>In a company with its own network, each TokenMeter can report its token counts, to see them by person and model. They go to a shared folder or to a report server of the company.</p>
    {folder === null && server === null && <>
      <div className="actions spaced">{choose('Choose shared folder…')}</div>
      <CodeForm label="Or connect to a report server with your connection code" working={working} act={act} />
    </>}
    {(folder !== null || server !== null) && <>
      {folder !== null
        ? <>
          <p className="folder">Shared folder: <code>{folder}</code></p>
          <form className="field" onSubmit={save}>
            <label>Your name in the reports<input required maxLength={80} pattern=".*\S.*" title="A name of up to 80 characters" value={name} onChange={e => setName(e.target.value)} /></label>
            <button type="submit" disabled={working}>{enabled ? 'Save changes' : 'Start reporting'}</button>
          </form>
        </>
        : <p className="folder">Report server: <code>{server?.address}</code>. Your name in the reports: <strong>{reporting.name}</strong></p>}
      <label className="check"><input type="checkbox" checked={includeTasks} onChange={e => changeTasks(e.target.checked)} /> Also report the names of my tasks</label>
      <p className="note">A report has this name and, for each day from now on, your models, requests, tokens and API estimates. It has no prompts, replies, file names or accounts. {folder !== null ? 'Everyone who can open the folder can read it.' : 'The administrator of the server decides who can read it.'}</p>
      {enabled
        ? <p className={problem ? 'banner warning' : 'note'} role="status">{problem && <span aria-hidden="true">!</span>} Reporting as {reporting.name}. {status(reporting)}</p>
        : <p className="note">Reporting is off.{(folder !== null || server?.reader) && ' You can still read the reports of others under Company.'}</p>}
      {server !== null && (!enabled || problem !== null) && <CodeForm label="New connection code" working={working} act={act} />}
      <div className="actions spaced">
        {enabled
          ? <button type="button" className="quiet" disabled={working} onClick={() => void act(() => setReporting(false, reporting.name, reporting.includeTasks))}>Stop reporting</button>
          : <>
            {server !== null && <button type="button" disabled={working} onClick={() => void act(() => setReporting(true, reporting.name, includeTasks))}>Start reporting</button>}
            {folder !== null && choose('Choose another folder…')}
            <button type="button" className="quiet" disabled={working} onClick={() => void act(forgetReportTarget)}>{folder !== null ? 'Stop using this folder' : 'Disconnect from this server'}</button>
          </>}
      </div>
      {enabled && <p className="note">Stop reporting before you choose another {folder !== null ? 'folder' : 'server'}. Reports that have already arrived stay there.</p>}
    </>}
  </section>;
}
