import { useState } from 'react';
import { deleteHistory, getGatewayToken, setSourceEnabled, type SourceName, type SourceView } from '../lib/desktop';
import { ago, plural, sourceLabels } from '../lib/format';

const about: Record<SourceName, string> = {
  claudeHistory: 'Reads token counts, model names and times from the session logs that Claude Code keeps on this computer. Prompts, replies and file paths are never stored.',
  claudeQuota: 'Shows the 5-hour and 7-day allowance that Claude Code passes to its status line. You add one command to your Claude Code settings yourself.',
  codexHistory: 'Reads token counts, model names and times from the session logs that Codex keeps on this computer. Prompts, replies and file paths are never stored.',
  codexQuota: 'Asks the Codex program on this computer for your current limits, about every 5 minutes. This starts Codex for a moment, and Codex uses its own sign-in to ask OpenAI. TokenMeter does not see the sign-in, and no model is called.',
  ollama: 'Opens a gateway on this computer in front of Ollama. Only requests that you send through the gateway are counted. Prompts and replies pass through and are never stored.',
  lmStudio: 'Opens a gateway on this computer in front of LM Studio. Only requests that you send through the gateway are counted. Prompts and replies pass through and are never stored.',
  telemetry: 'Measures the power of this computer’s graphics card or processor, where the system allows it. The result covers all programs, not only AI work.',
};

const states: Record<SourceView['state'], [icon: string, label: string]> = {
  off: ['○', 'Off'],
  active: ['✓', 'On'],
  importing: ['…', 'Importing'],
  paused: ['‖', 'Paused'],
  folderMissing: ['!', 'No logs found'],
  toolMissing: ['!', 'Codex not found'],
  unsupported: ['!', 'Not available'],
  error: ['!', 'Not working'],
};

const sensorLabels: Record<string, string> = {
  nvidia_board: 'NVIDIA graphics card',
  amd_gpu_soc: 'AMD graphics chip',
  cpu_package: 'Processor',
};

function Field({ label, value, focus }: { label: string; value: string; focus?: boolean }) {
  const [copied, setCopied] = useState(false);
  return <div className="field">
    <label>{label}<input readOnly autoFocus={focus} value={value} onFocus={event => event.currentTarget.select()} /></label>
    {navigator.clipboard && <button type="button" className="quiet" onClick={() => {
      navigator.clipboard.writeText(value).then(() => setCopied(true), () => setCopied(false));
    }}>{copied ? 'Copied' : 'Copy'}</button>}
  </div>;
}

/** What could not be counted. A gap is shown and never estimated. */
function gaps(source: SourceView): string[] {
  const gateway = source.gateway;
  return [
    source.linesRejected > 0 && `${plural(source.linesRejected, 'line')} had an unknown format and ${source.linesRejected === 1 ? 'was' : 'were'} not counted.`,
    source.linesOversized > 0 && `${plural(source.linesOversized, 'line')} ${source.linesOversized === 1 ? 'was' : 'were'} too long to read.`,
    source.filesFailed > 0 && `${plural(source.filesFailed, 'file')} could not be read.`,
    source.filesWithoutUsage > 0 && `${plural(source.filesWithoutUsage, 'session')} only ${source.filesWithoutUsage === 1 ? 'has' : 'have'} a running total, which cannot be assigned to requests.`,
    gateway && gateway.unreachable > 0 && `${plural(gateway.unreachable, 'request')} could not reach the local server.`,
    gateway && gateway.unread > 0 && `${plural(gateway.unread, 'reply', 'replies')} had no readable token count.`,
    gateway && gateway.refused > 0 && `${plural(gateway.refused, 'request')} without the right access token ${gateway.refused === 1 ? 'was' : 'were'} refused.`,
    gateway && gateway.lost > 0 && `${plural(gateway.lost, 'request')} could not be recorded in time.`,
  ].filter(text => typeof text === 'string');
}

function Source({ source, act }: { source: SourceView; act: (work: () => Promise<unknown>) => Promise<void> }) {
  const [token, setToken] = useState<string | null>(null);
  // After the question is gone, the focus returns to the button that asked it.
  const [asked, setAsked] = useState(false);
  const [confirming, setConfirming] = useState(false);
  const on = source.state !== 'off';
  const [icon, label] = states[source.state];
  const name = sourceLabels[source.name];
  const found = gaps(source);
  return <li className="card source">
    <div className="card-head">
      <h2>{name}</h2>
      <span className={`state state-${source.state}`}><span aria-hidden="true">{icon}</span> {label}{source.state === 'importing' && `, ${plural(source.filesRemaining, 'file')} left`}</span>
    </div>
    <p>{about[source.name]}</p>
    {on && source.lastSuccessMs !== null && <p className="note">Last read {ago(source.lastSuccessMs)}.</p>}
    {on && source.gateway && <div className="setup">
      <p>In your client, use this address in place of <code>{source.gateway.runtime}</code>, and send the access token as a bearer token or API key.</p>
      <Field label="Gateway address" value={source.gateway.address} />
      {token ? <Field label="Access token" value={token} focus /> : <button type="button" className="quiet" onClick={() => act(async () => setToken(await getGatewayToken(source.name)))}>Show access token</button>}
    </div>}
    {on && source.quota && <div className="setup">
      {source.quota.command ? <>
        <p>Set this as the status line command in your Claude Code settings. It works in Bash, Zsh and Git Bash, and it replaces a status line that you already use.</p>
        <Field label="Status line command" value={source.quota.command} />
      </> : <p>The Claude Code helper is missing from this installation. Install TokenMeter again to use this source.</p>}
      {!source.quota.reading?.five_hour && !source.quota.reading?.seven_day && <p className="note">Waiting for the first report from Claude Code.</p>}
    </div>}
    {source.name === 'codexQuota' && <>
      {source.state === 'toolMissing' && <p>TokenMeter did not find Codex. Install it, or add its folder to your PATH and start TokenMeter again.</p>}
      {source.state === 'unsupported' && <p>Codex cannot report limits. Sign in to Codex with a ChatGPT account, or update it, then choose Refresh.</p>}
      {source.state === 'active' && source.lastSuccessMs === null && <p className="note">Waiting for the first answer from Codex.</p>}
      {source.state === 'active' && source.lastSuccessMs !== null && !source.limits.length && <p>Codex reported no limits for this account.</p>}
    </>}
    {source.name === 'telemetry' && source.state === 'unsupported' && <p>This computer has no power sensor that TokenMeter can read without special permission.</p>}
    {source.sensors.length > 0 && <ul className="plain">{source.sensors.map((sensor, index) => <li key={index}>
      {sensorLabels[sensor.component] ?? 'Sensor'}: {!sensor.readable ? 'not readable' : sensor.powerMilliwatts === null ? 'measuring' : `${(sensor.powerMilliwatts / 1000).toLocaleString(undefined, { maximumFractionDigits: 1 })} W`}
    </li>)}</ul>}
    {found.length > 0 && <ul className="gaps">{found.map(text => <li key={text}>{text}</li>)}</ul>}
    <div className="actions">
      <button type="button" className={on ? 'quiet' : undefined} aria-label={`Turn ${on ? 'off' : 'on'} ${name}`} onClick={() => {
        setToken(null);
        void act(() => setSourceEnabled(source.name, !on));
      }}>{on ? 'Turn off' : 'Turn on'}</button>
      {!source.name.endsWith('Quota') && (confirming ? <span className="confirm" role="group" aria-label={`Delete history of ${name}`}>
        <span id={`delete-${source.name}`}>Delete everything recorded from this source? This cannot be undone. {source.name.endsWith('History') && 'The tool’s own logs stay, and TokenMeter does not read the same entries again.'}</span>
        <button type="button" className="danger" onClick={() => {
          setConfirming(false);
          void act(() => deleteHistory(source.name));
        }}>Delete history</button>
        <button type="button" className="quiet" autoFocus aria-describedby={`delete-${source.name}`} onClick={() => setConfirming(false)}>Keep it</button>
      </span> : <button type="button" className="quiet" autoFocus={asked} aria-label={`Delete history of ${name}`} onClick={() => {
        setAsked(true);
        setConfirming(true);
      }}>Delete history…</button>)}
    </div>
  </li>;
}

export function Sources({ sources, act }: { sources: SourceView[]; act: (work: () => Promise<unknown>) => Promise<void> }) {
  return <ul className="sources">{sources.map(source => <Source key={source.name} source={source} act={act} />)}</ul>;
}
