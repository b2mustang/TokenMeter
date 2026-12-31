import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { invoke, isTauri } from '@tauri-apps/api/core';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { App } from './App';
import { ticks } from './components/ColumnChart';
import { addCloudEnergy, addCosts, addTotals, dayBoundaries, duration, listPrice, monthBoundaries, parseMicros, windowLabel } from './lib/format';
import { whole } from './lib/shape';
import * as synthetic from './test/synthetic';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(), isTauri: vi.fn() }));

type Arguments = Record<string, unknown> & { boundaries: number[] };
type Replies = Record<string, (input: Arguments) => unknown>;
const calls = (command: string) => vi.mocked(invoke).mock.calls.filter(call => call[0] === command).map(call => call[1]);

/** Answer each command as the native service would. */
function service(replies: Replies = {}) {
  const all: Replies = {
    get_app_status: () => synthetic.status,
    get_overview: () => synthetic.busyOverview(),
    get_usage: ({ boundaries }) => synthetic.usage(boundaries),
    get_energy: ({ boundaries }) => synthetic.energy(boundaries),
    get_rates: () => synthetic.rates,
    get_preferences: () => synthetic.preferences,
    get_tasks: () => synthetic.tasks(),
    get_reporting: () => synthetic.reporting,
    get_company_report: () => synthetic.company(),
    ...replies,
  };
  vi.mocked(invoke).mockImplementation(async (command, input) => (all[command] ?? (() => null))(input as Arguments));
}
/** A keyboard user is on the button that they press. */
const click = (name: string | RegExp) => {
  const button = screen.getByRole('button', { name });
  button.focus();
  fireEvent.click(button);
};
const focused = () => document.activeElement?.getAttribute('aria-label') ?? document.activeElement?.textContent;

beforeEach(() => {
  vi.resetAllMocks();
  vi.mocked(isTauri).mockReturnValue(true);
});
afterEach(cleanup);

describe('starting', () => {
  it('explains a missing desktop bridge without calling it', () => {
    vi.mocked(isTauri).mockReturnValue(false);
    render(<App />);
    expect(screen.getByRole('status').textContent).toMatch(/open the tokenmeter desktop app/i);
    expect(invoke).not.toHaveBeenCalled();
  });

  it('waits for the service and shows no figure before it answers', async () => {
    service({ get_overview: () => Promise.reject('notRunning') });
    render(<App />);
    await waitFor(() => expect(calls('get_overview').length).toBe(1));
    expect(screen.getByRole('status').textContent).toContain('Starting');
    expect(screen.getByRole('alert').textContent).toBe('');
    expect(screen.queryByText('Tokens')).toBeNull();
  });

  it('asks for a choice of sources while everything is off', async () => {
    service({
      get_overview: synthetic.emptyOverview, get_usage: ({ boundaries }) => ({ ...synthetic.usage(boundaries), rows: [] }),
      get_energy: () => [], get_rates: () => [],
    });
    render(<App />);
    await screen.findByText(/every source is off until you turn it on/i);
    expect(screen.queryByText('Tokens')).toBeNull();
    expect(screen.queryByRole('button', { name: /pause/i })).toBeNull();
    click('Choose sources');
    click('Turn on Codex');
    await waitFor(() => expect(calls('set_source_enabled')).toEqual([{ source: 'codexHistory', enabled: true }]));
  });

  it.each([
    ['a known code', 'secretStore', /cannot use the credential store/i],
    ['an unexpected error', new Error('synthetic-private-detail'), /could not read its data/i],
  ])('explains %s without showing raw text', async (_, error, message) => {
    service({ get_usage: () => Promise.reject(error) });
    render(<App />);
    await waitFor(() => expect(screen.getByRole('alert').textContent).toMatch(message));
    expect(document.body.textContent).not.toContain('synthetic-private-detail');
  });

  it.each([
    ['an unknown state', () => ({ ...synthetic.emptyOverview(), sources: [{ ...synthetic.emptyOverview().sources[0], state: 'invented' }] })],
    ['a missing field', () => ({ problem: null, sources: [] })],
  ])('rejects %s', async (_, reply) => {
    service({ get_overview: reply });
    render(<App />);
    await waitFor(() => expect(screen.getByRole('alert').textContent).toMatch(/could not read its data/i));
  });
});

describe('overview', () => {
  it('shows totals and never turns an unreported count into zero', async () => {
    service({
      get_energy: () => [],
      get_usage: ({ boundaries }) => {
        const reply = synthetic.usage(boundaries);
        const [row] = reply.rows;
        const none = { known: null, unknownEvents: 2 };
        const listCost = { nanoUsd: null, priced: 0, atLeast: 0, unpriced: 2 };
        return { ...reply, rows: [
          { ...row, listCost, requests: 2, input: none, output: { known: '0', unknownEvents: 0 }, total: none },
          { ...row, model: 'synthetic-exact', total: { known: '9007199254740993', unknownEvents: 1 } },
        ] };
      },
    });
    render(<App />);
    const table = await screen.findByRole('table');
    const cells = within(within(table).getByRole('row', { name: /synthetic-large/ })).getAllByRole('cell').map(c => c.textContent);
    expect(cells[1]).toBe('–');
    expect(cells[4]).toBe('0');
    expect(cells[6]).toBe('–');
    expect(cells[7]).toBe('–');
    // Larger than a JavaScript number can hold exactly.
    expect(within(table).getByRole('row', { name: /synthetic-exact/ }).textContent).toContain('9,007,199,254,740,993');
    expect(screen.getByText('3 requests reported no total')).toBeDefined();
  });

  it('keeps allowance, energy and tokens apart and says what each covers', async () => {
    service();
    render(<App />);
    await screen.findByText('12.5% used');
    expect(screen.getByText(/this reading is out of date/i)).toBeDefined();
    expect(screen.getByText(/do not say which account/i)).toBeDefined();
    expect(screen.getByText('Graphics energy').parentElement?.textContent).toMatch(/kWh.*at your local rate.*Measured for .* of /);
    expect(screen.getByText(/not only AI work/)).toBeDefined();
    expect(screen.getByText(/3 requests without a recorded time are not shown/)).toBeDefined();
  });

  it('shows four kinds of cost apart and never adds them', async () => {
    service({
      get_usage: ({ boundaries }) => {
        const reply = synthetic.usage(boundaries);
        const [claude, codex, , ollama] = reply.rows;
        return { ...reply, rows: [
          { ...claude, listCost: { nanoUsd: '1234567890', priced: 3, atLeast: 0, unpriced: 1 } },
          { ...codex, listCost: { nanoUsd: '1000000000', priced: 2, atLeast: 2, unpriced: 0 } },
          { ...ollama, source: 'ollama', model: 'synthetic-local', listCost: null },
        ] };
      },
      get_energy: ({ boundaries }) => synthetic.energy(boundaries).slice(0, 1),
      get_preferences: () => ({ ...synthetic.preferences, subscriptions: [
        { name: 'Plan A', currency: 'USD', pricePerMonth: '20.50' },
        { name: 'Plan B', currency: 'USD', pricePerMonth: '100' },
        { name: 'Plan C', currency: 'EUR', pricePerMonth: '9' },
      ] }),
    });
    render(<App />);
    const card = (await screen.findByRole('heading', { name: 'Costs' })).closest('section')!;
    expect([...card.querySelectorAll('dt')].map(e => [e.textContent, e.parentElement!.querySelector('strong')!.textContent])).toEqual([
      ['Your subscriptions', '$120.50 + €9.00 per month'],
      ['The same tokens at API prices', 'at least $2.23'],
      ['Electricity on this computer', '$0.03'],
      ['Electricity of cloud models', 'Unavailable'],
    ]);
    expect(card.textContent).toContain('Estimate for 5 requests in 30 days');
    expect(card.textContent).toMatch(/1 request left out.*2 requests may cost more/);
    expect(card.textContent).toMatch(/does not add them together.*is not a bill.*Jan 5, 2026/);
    const price = (name: RegExp) => within(screen.getByRole('row', { name })).getAllByRole('cell').at(-1)!;
    expect(price(/synthetic-large/).textContent).toBe('$1.231 left out');
    expect(price(/synthetic-code/).textContent).toBe('at least $1.00');
    expect(price(/synthetic-local/).textContent).toBe('–');
  });

  it('shows assumed cloud energy as a range and says that it is assumed', async () => {
    const energy = (low: string, high: string, costs: object[], more = {}) => ({
      lowNanowattHours: low, highNanowattHours: high, estimated: 1, leftOut: 0, withoutRate: 0, costs, ...more,
    });
    let costs = [{ currency: 'USD', lowMicros: '40000', highMicros: '120000' }];
    service({
      get_usage: ({ boundaries }) => {
        const reply = synthetic.usage(boundaries);
        return { ...reply, rows: [
          { ...reply.rows[0], cloudEnergy: energy('500000000000', '1500000000000', costs, { leftOut: 2 }) },
          { ...reply.rows[1], cloudEnergy: energy('1000000000', '1000000000', costs, { withoutRate: 1 }) },
        ] };
      },
    });
    render(<App />);
    const figure = async () => (await screen.findByText('Electricity of cloud models')).parentElement!.textContent;
    expect(await figure()).toMatch(/\$0\.08 to \$0\.24501 Wh to 1\.5 kWh at your cloud rate/);
    expect(await figure()).toMatch(/by your own assumption, not measured.*2 requests left out.*1 request without a cloud rate/i);
    cleanup();
    costs = [];
    render(<App />);
    expect(await figure()).toMatch(/models501 Wh to 1\.5 kWhBy your own/);
  });

  it('never presents a missing cost as free', async () => {
    service({
      get_usage: ({ boundaries }) => {
        const reply = synthetic.usage(boundaries);
        return { ...reply, rows: [{ ...reply.rows[0], listCost: { nanoUsd: null, priced: 0, atLeast: 0, unpriced: 4 } }] };
      },
      get_energy: () => [],
      get_preferences: () => ({ ...synthetic.preferences, subscriptions: [] }),
    });
    render(<App />);
    const card = (await screen.findByRole('heading', { name: 'Costs' })).closest('section')!;
    expect([...card.querySelectorAll('strong')].map(e => e.textContent)).toEqual(['None entered', 'No known price', 'Not measured', 'Unavailable']);
    expect(card.textContent).not.toMatch(/[$€]\d/);
    click('Enter a subscription');
    expect(screen.getByRole('region', { name: 'Subscriptions' })).toBeDefined();
  });

  it('names each Codex limit and never shows zero for a missing answer', async () => {
    service();
    render(<App />);
    const card = (await screen.findByRole('heading', { name: 'Codex allowance' })).closest('section')!;
    expect([...card.querySelectorAll('dt')].map(e => e.textContent)).toEqual(['5-hour window', '7-day window', 'Synthetic limit, 1-hour window']);
    expect(within(card).getByText('31% used')).toBeDefined();
    expect(within(card).getByText('0% used')).toBeDefined();
    cleanup();
    const signedOut = synthetic.busyOverview();
    Object.assign(signedOut.sources[3], { state: 'unsupported', lastSuccessMs: null, limits: [] });
    service({ get_overview: () => signedOut });
    render(<App />);
    fireEvent.click(await screen.findByRole('button', { name: 'Sources' }));
    expect(screen.getByText(/Sign in to Codex with a ChatGPT account/)).toBeDefined();
    expect(screen.queryByRole('button', { name: 'Delete history of Codex allowance' })).toBeNull();
    click('Overview');
    expect(screen.queryByRole('heading', { name: 'Codex allowance' })).toBeNull();
  });

  it('offers every chart value by keyboard and as a table', async () => {
    service();
    render(<App />);
    const chart = await screen.findByRole('img', { name: /tokens by day/i });
    fireEvent.keyDown(chart, { key: 'Home' });
    const shown = document.querySelector('.tooltip')!;
    expect(shown.textContent).toContain('71,000Claude Code');
    expect(shown.textContent).toContain('94,000Total');
    fireEvent.keyDown(chart, { key: 'Escape' });
    expect(document.querySelector('.tooltip')).toBeNull();
    fireEvent.click(screen.getAllByRole('button', { name: 'Show table' })[0]);
    expect(screen.getAllByRole('row').some(r => r.textContent?.endsWith('71,00023,000–94,000'))).toBe(true);
  });

  it('requests whole local days for the chosen period and exports the same period', async () => {
    service({ export_usage: () => 'synthetic.csv' });
    render(<App />);
    await screen.findByText('Tokens by day');
    expect(calls('get_usage')[0]).toEqual({ boundaries: dayBoundaries(30) });
    click('Last 7 days');
    await waitFor(() => expect(calls('get_usage').at(-1)).toEqual({ boundaries: dayBoundaries(7) }));
    click('Export CSV');
    await screen.findByText('Saved synthetic.csv in your Downloads folder.');
    expect(calls('export_usage')).toEqual([{ format: 'csv', boundaries: dayBoundaries(7) }]);
  });

  it('shows and exports a year by month', async () => {
    service({ export_usage: () => 'synthetic.json' });
    render(<App />);
    await screen.findByText('Tokens by day');
    click('Last 12 months');
    await screen.findByText('Tokens by month');
    expect(calls('get_usage').at(-1)).toEqual({ boundaries: monthBoundaries(12) });
    expect(calls('get_energy').at(-1)).toEqual({ boundaries: monthBoundaries(12) });
    expect(screen.getByText(/^Estimate for .* in 12 months$/)).toBeDefined();
    const chart = screen.getByRole('img', { name: /^Tokens by month\. Use the arrow keys to read each month/ });
    fireEvent.keyDown(chart, { key: 'End' });
    const thisMonth = new Date().toLocaleDateString(undefined, { month: 'short', year: 'numeric' });
    expect(document.querySelector('.tooltip')!.textContent).toContain(thisMonth);
    click('Export JSON');
    await screen.findByText('Saved synthetic.json in your Downloads folder.');
    expect(calls('export_usage')).toEqual([{ format: 'json', boundaries: monthBoundaries(12) }]);
  });

  it('filters what it can by tool and model, and says what it cannot', async () => {
    service();
    render(<App />);
    const select = await screen.findByLabelText('Show');
    expect([...select.querySelectorAll('option')].map(o => o.textContent)).toEqual([
      'All tools and models', 'All of Claude Code', 'synthetic-large', 'All of Codex', 'synthetic-code', 'All of Ollama', 'synthetic-local:8b',
    ]);
    const models = () => within(screen.getByRole('region', { name: 'Tokens by model' })).getAllByRole('rowheader').map(h => h.textContent);
    const tile = (label: string) => screen.getByText(label, { selector: 'dt' }).parentElement!.textContent;
    expect(models().length).toBe(3);
    expect(screen.queryByText(/for your choice only/)).toBeNull();
    const [everything, energy] = [tile('Tokens'), tile('Graphics energy')];
    fireEvent.change(select, { target: { value: 'codexHistory' } });
    expect(models()).toEqual(['synthetic-codeCodex']);
    expect(tile('Tokens')).not.toBe(everything);
    expect(tile('Graphics energy')).toBe(energy);
    expect(screen.getByText(/exports still cover everything/)).toBeTruthy();
    // A model name can contain the separator, and one model can belong to two tools.
    fireEvent.change(select, { target: { value: 'ollama/synthetic-local:8b' } });
    expect(models()).toEqual(['synthetic-local:8bOllama']);
    expect(tile('The same tokens at API prices')).toContain('Not applicable');
    // The choice stays when another period has nothing for it.
    service({ get_usage: ({ boundaries }) => {
      const reply = synthetic.usage(boundaries);
      return { ...reply, rows: reply.rows.filter(row => row.source === 'claudeHistory') };
    } });
    click('Last 7 days');
    await screen.findByText(/^No requests for synthetic-local:8b in Ollama were recorded/);
    expect((screen.getByLabelText('Show') as HTMLSelectElement).value).toBe('ollama/synthetic-local:8b');
    fireEvent.change(screen.getByLabelText('Show'), { target: { value: '' } });
    expect(screen.queryByLabelText('Show')).toBeNull();
    expect(models()).toEqual(['synthetic-largeClaude Code']);
  });

  it('pauses, and warns when the key is unavailable while history stays visible', async () => {
    service({ get_overview: () => ({ ...synthetic.busyOverview(), paused: true, problem: 'secretStore' }) });
    render(<App />);
    await screen.findByText(/collecting is paused/i);
    expect(screen.getByRole('alert').textContent).toMatch(/collection is stopped/i);
    expect(screen.getByText('Tokens by day')).toBeDefined();
    click('Resume collecting');
    await waitFor(() => expect(calls('set_paused')).toEqual([{ paused: false }]));
  });
});

describe('sources and rates', () => {
  it('shows gaps, asks for a token only on request, and confirms a deletion', async () => {
    service({ get_gateway_token: () => 'synthetic-token', delete_history: () => 4 });
    render(<App />);
    fireEvent.click(await screen.findByRole('button', { name: 'Sources' }));
    expect(screen.getByText('2 sessions only have a running total, which cannot be assigned to requests.')).toBeDefined();
    expect(screen.getByText('2 requests could not reach the local server.')).toBeDefined();
    expect(screen.getByText(/Importing, 12 files left/)).toBeDefined();
    expect(calls('get_gateway_token')).toEqual([]);
    click('Show access token');
    expect(await screen.findByDisplayValue('synthetic-token')).toBe(document.activeElement);
    click('Delete history of Codex');
    expect(calls('delete_history')).toEqual([]);
    // The focus starts on the harmless answer and never gets lost.
    expect(focused()).toBe('Keep it');
    click('Keep it');
    expect(focused()).toBe('Delete history of Codex');
    click('Delete history of Codex');
    click('Delete history');
    await waitFor(() => expect(calls('delete_history')).toEqual([{ source: 'codexHistory' }]));
    expect(focused()).toBe('Delete history of Codex');
  });

  it('edits local and cloud rates separately and explains a refused rate', async () => {
    const refuse = vi.fn().mockRejectedValueOnce('rateOrder').mockResolvedValue(null);
    service({ set_rate: refuse });
    render(<App />);
    fireEvent.click(await screen.findByRole('button', { name: 'Rates' }));
    const cloud = screen.getByRole('region', { name: 'Cloud electricity rate' });
    expect(within(screen.getByRole('region', { name: 'Local electricity rate' })).getByText('$0.15 per kWh')).toBeDefined();
    expect(within(cloud).getByText('No rate set.')).toBeDefined();
    fireEvent.change(within(cloud).getByLabelText('Price per kWh'), { target: { value: '0,08' } });
    fireEvent.change(within(cloud).getByLabelText('Currency'), { target: { value: 'eur' } });
    fireEvent.submit(cloud.querySelector('form')!);
    await screen.findByText(/start must be later/i);
    expect(calls('set_rate')).toEqual([{ rate: { series: 'cloud', currency: 'EUR', pricePerKwh: '0.08', taxes: 'unknown', fromMs: null } }]);
  });

  it('keeps the focus and the choices of a saved rate', async () => {
    let rates = synthetic.rates;
    service({
      get_rates: () => rates,
      set_rate: () => { rates = rates.map(rate => ({ ...rate, fromMs: rate.fromMs + 1_000 })); return null; },
    });
    render(<App />);
    fireEvent.click(await screen.findByRole('button', { name: 'Rates' }));
    const card = within(screen.getByRole('region', { name: 'Local electricity rate' }));
    const price = card.getByLabelText('Price per kWh') as HTMLInputElement;
    fireEvent.change(price, { target: { value: '0.20' } });
    const save = card.getByRole('button', { name: 'Save rate' });
    save.focus();
    fireEvent.submit(save.closest('form')!);
    await waitFor(() => expect(price.value).toBe(''));
    await waitFor(() => expect(calls('get_rates').length).toBeGreaterThan(1));
    expect(save.isConnected && document.activeElement === save).toBe(true);
    expect((card.getByLabelText('Currency') as HTMLInputElement).value).toBe('USD');
  });
});

describe('tasks', () => {
  const open = async (replies: Replies = {}) => {
    service(replies);
    render(<App />);
    fireEvent.click(await screen.findByRole('button', { name: 'Tasks' }));
    await screen.findByRole('heading', { name: 'Measure a task' });
  };

  it('starts a named task and reads tasks only on their page', async () => {
    let tasks = [] as object[];
    service({ get_tasks: () => tasks, start_task: () => { tasks = synthetic.tasks().slice(0, 1); return null; } });
    render(<App />);
    await screen.findByText('Tokens by day');
    expect(calls('get_tasks')).toEqual([]);
    click('Tasks');
    const field = await screen.findByLabelText('Task name') as HTMLInputElement;
    expect(screen.queryByRole('heading', { name: 'Your tasks' })).toBeNull();
    expect(screen.getByText(/other AI work at the same time is included/)).toBeDefined();
    fireEvent.change(field, { target: { value: ' Fix the login page ' } });
    fireEvent.submit(field.closest('form')!);
    await screen.findByRole('heading', { name: 'Your tasks' });
    expect(calls('start_task')).toEqual([{ name: 'Fix the login page' }]);
    expect(field.value).toBe('');
  });

  it('compares tasks and shows the models of the chosen one', async () => {
    await open({ export_tasks: () => 'synthetic-tasks.csv' });
    const list = within(screen.getByRole('region', { name: 'Your tasks' }));
    const cells = (name: RegExp) => within(list.getByRole('row', { name })).getAllByRole('cell').map(c => c.textContent);
    expect(cells(/login page/)).toEqual(['1 h 30 min', '35', '846,200', '$1.86']);
    // Nothing recorded is not the same as zero tokens or a price of zero.
    expect(cells(/report/)).toEqual(['2 h', '0', '–', '–']);
    const card = () => screen.getByRole('region', { name: 'Fix the login page' });
    expect(within(card()).getAllByRole('rowheader').map(h => h.textContent)).toEqual(['synthetic-largeClaude Code', 'synthetic-local:8bOllama']);
    expect(card().textContent).toMatch(/to now, in 2 periods.*Graphics energy41 Wh.*All programs, measured for 1 h 25 min/);
    expect(within(card()).queryByRole('button', { name: 'Continue this task' })).toBeNull();
    click('Write the report');
    const other = screen.getByRole('region', { name: 'Write the report' });
    expect(within(other).getByText('No requests were recorded during this task.')).toBeDefined();
    click('Continue this task');
    await waitFor(() => expect(calls('start_task')).toEqual([{ name: 'Write the report' }]));
    click('Export CSV');
    await screen.findByText('Saved synthetic-tasks.csv in your Downloads folder.');
    expect(calls('export_tasks')).toEqual([{ format: 'csv' }]);
  });

  it('asks before it deletes a task and keeps the focus', async () => {
    let tasks = synthetic.tasks();
    await open({ get_tasks: () => tasks, delete_task: () => { tasks = tasks.slice(1); return null; } });
    click('Delete task…');
    expect(focused()).toBe('Keep it');
    click('Keep it');
    expect(focused()).toBe('Delete task…');
    expect(calls('delete_task')).toEqual([]);
    click('Delete task…');
    click('Delete task');
    await screen.findByRole('region', { name: 'Write the report' });
    expect(calls('delete_task')).toEqual([{ task: 'synthetic-task-1' }]);
    expect(focused()).toBe('Measure a task');
  });

  it('shows a running task on every page until it is stopped', async () => {
    let task: object | null = { name: 'Fix the login page', startedMs: Date.now() - 60_000 };
    service({ get_overview: () => ({ ...synthetic.busyOverview(), task }), stop_task: () => { task = null; return null; } });
    render(<App />);
    await screen.findByText(/has been running since/);
    click('Rates');
    expect(screen.getByText(/has been running since/).textContent).toContain('Fix the login page');
    click('Stop task');
    await waitFor(() => expect(screen.queryByText(/has been running since/)).toBeNull());
  });

  it('says when nothing can be recorded', async () => {
    await open({ get_overview: synthetic.emptyOverview, get_tasks: () => [] });
    expect(screen.getByText(/Every source is off, so nothing can be recorded yet/)).toBeDefined();
  });
});

describe('company reports', () => {
  const chosen = { ...synthetic.reporting, folder: 'S:/synthetic-share' };
  const open = async (replies: Replies = {}) => {
    service({ get_reporting: () => chosen, ...replies });
    render(<App />);
    fireEvent.click(await screen.findByRole('button', { name: 'Company' }));
  };
  const table = (name: string) => within(screen.getByRole('region', { name }));
  const cells = (name: string, row: RegExp) => within(table(name).getByRole('row', { name: row })).getAllByRole('cell').map(c => c.textContent);

  it('starts under a name only after a folder was chosen', async () => {
    let reporting = { ...synthetic.reporting };
    service({
      get_reporting: () => reporting,
      choose_report_folder: () => { reporting = { ...chosen }; return true; },
      set_reporting: input => { reporting = { ...reporting, ...input }; return null; },
      forget_report_target: () => { reporting = { ...synthetic.reporting }; return null; },
    });
    render(<App />);
    await screen.findByText('Tokens by day');
    expect(screen.queryByRole('button', { name: 'Company' })).toBeNull();
    click('Settings');
    expect(screen.queryByLabelText('Your name in the reports')).toBeNull();
    click('Choose shared folder…');
    const field = await screen.findByLabelText('Your name in the reports') as HTMLInputElement;
    expect(screen.getByText('S:/synthetic-share')).toBeDefined();
    expect(screen.getByText(/Reporting is off/)).toBeDefined();
    expect(calls('set_reporting')).toEqual([]);
    expect((screen.getByLabelText('Also report the names of my tasks') as HTMLInputElement).checked).toBe(false);
    fireEvent.change(field, { target: { value: ' Dana Example ' } });
    fireEvent.submit(field.closest('form')!);
    await screen.findByText(/Reporting as Dana Example. The first report is on its way/);
    expect(calls('set_reporting')).toEqual([{ enabled: true, name: 'Dana Example', includeTasks: false }]);
    fireEvent.click(screen.getByLabelText('Also report the names of my tasks'));
    await waitFor(() => expect(calls('set_reporting')[1]).toEqual({ enabled: true, name: 'Dana Example', includeTasks: true }));
    // The last report still has to reach the old folder.
    expect(screen.queryByRole('button', { name: 'Stop using this folder' })).toBeNull();
    click('Stop reporting');
    await screen.findByText(/Reporting is off/);
    expect(calls('set_reporting')[2]).toEqual({ enabled: false, name: 'Dana Example', includeTasks: true });
    click('Stop using this folder');
    await screen.findByRole('button', { name: 'Choose shared folder…' });
    expect(screen.queryByRole('button', { name: 'Company' })).toBeNull();
  });

  it('says when a report did not arrive', async () => {
    service({ get_reporting: () => ({ ...chosen, enabled: true, name: 'Dana Example', problem: 'reportFolder', writtenMs: 0 }) });
    render(<App />);
    fireEvent.click(await screen.findByRole('button', { name: 'Settings' }));
    expect(screen.getByText(/The last report did not arrive. TokenMeter cannot open the shared folder/)).toBeDefined();
  });

  it('connects to a server with a code that does not stay in the window', async () => {
    let reporting: Record<string, unknown> = { ...synthetic.reporting };
    const code = 'tokenmeter://synthetic';
    let connect: () => unknown = () => Promise.reject('reportCertificate');
    service({
      get_reporting: () => reporting,
      set_report_server: () => connect(),
      set_reporting: input => { reporting = { ...reporting, ...input }; return null; },
    });
    render(<App />);
    fireEvent.click(await screen.findByRole('button', { name: 'Settings' }));
    const enter = (label: RegExp) => {
      const field = screen.getByLabelText(label) as HTMLInputElement;
      fireEvent.change(field, { target: { value: ` ${code}\n` } });
      fireEvent.submit(field.closest('form')!);
      return field;
    };
    expect(enter(/connection code/).value).toBe('');
    await screen.findByText(/Another server answers at this address/);
    connect = () => { reporting = { ...reporting, name: 'Dana Example', server: { address: 'reports.example:47800', reader: false } }; return 'Dana Example'; };
    enter(/connection code/);
    await screen.findByText('reports.example:47800');
    expect(calls('set_report_server')).toEqual([{ code }, { code }]);
    // The name belongs to the code, and only some people may read all reports.
    expect(screen.queryByLabelText('Your name in the reports')).toBeNull();
    expect(screen.queryByRole('button', { name: 'Company' })).toBeNull();
    click('Start reporting');
    await screen.findByText(/Reporting as Dana Example/);
    expect(calls('set_reporting')).toEqual([{ enabled: true, name: 'Dana Example', includeTasks: false }]);
    expect(screen.queryByLabelText('New connection code')).toBeNull();
    reporting = { ...reporting, problem: 'reportKey', server: { address: 'reports.example:47800', reader: true } };
    click('Refresh');
    await screen.findByText(/does not accept your connection code/);
    expect(screen.getByLabelText('New connection code')).toBeDefined();
    expect(screen.getByRole('button', { name: 'Company' })).toBeDefined();
  });

  it('shows tokens by person, model and task', async () => {
    await open({ export_company_report: () => 'synthetic-company.csv' });
    await screen.findByRole('heading', { name: 'Usage by person' });
    const people = table('Usage by person').getAllByRole('rowheader').map(h => h.textContent);
    expect(people).toEqual(['Everyone3 people', 'Dana Example2 computers, model server', 'Alex Example', 'Kim Example']);
    expect(cells('Usage by person', /Everyone/).slice(0, 2)).toEqual(['46', '944,000']);
    expect(cells('Usage by person', /Dana/).slice(0, 2)).toEqual(['34', '635,000']);
    // A person without usage in this period is not the same as a person with zero tokens.
    expect(cells('Usage by person', /Kim/).slice(0, 3)).toEqual(['0', '–', '–']);
    expect(table('Models: Everyone').getAllByRole('rowheader').length).toBe(3);
    click('Dana Example');
    expect(table('Models: Dana Example').getAllByRole('rowheader').map(h => h.textContent)).toEqual(['synthetic-largeClaude Code', 'synthetic-local:8bOllama']);
    expect(cells('Models: Dana Example', /large/)[0]).toBe('30');
    expect(cells('Tasks: Dana Example', /login/).slice(0, 2)).toEqual(['14', '115,000']);
    click('Kim Example');
    expect(screen.getByText('No requests were reported in this period.')).toBeDefined();
    expect(screen.queryByRole('region', { name: /^Tasks/ })).toBeNull();
    click('Last 90 days');
    await waitFor(() => expect(calls('get_company_report')).toEqual([{ days: 30 }, { days: 90 }]));
    click('Export CSV');
    await screen.findByText('Saved synthetic-company.csv in your Downloads folder.');
    expect(calls('export_company_report')).toEqual([{ format: 'csv', days: 90 }]);
  });

  it('explains damaged reports, an empty folder and a lost network', async () => {
    let reply: () => unknown = () => ({ ...synthetic.company(), unreadable: 2 });
    await open({ get_company_report: () => reply() });
    await screen.findByText(/2 reports could not be read and are left out/);
    reply = () => ({ ...synthetic.company(), people: [] });
    click('Read again');
    await screen.findByText('No reports yet');
    reply = () => Promise.reject('reportFolder');
    click('Read again');
    await screen.findByText(/cannot open the shared folder/);
    // Old numbers do not stay behind as if they were current.
    expect(screen.queryByText('No reports yet')).toBeNull();
    expect(screen.queryByRole('region', { name: 'Usage by person' })).toBeNull();
  });
});

describe('subscriptions', () => {
  it('adds and removes an amount without touching other choices', async () => {
    let stored = { ...synthetic.preferences, runInBackground: true, alertPercent: 80 as number | null };
    service({
      get_preferences: () => stored,
      set_preferences: input => { stored = (input as unknown as { preferences: typeof stored }).preferences; return null; },
    });
    render(<App />);
    fireEvent.click(await screen.findByRole('button', { name: 'Rates' }));
    const card = screen.getByRole('region', { name: 'Subscriptions' });
    expect(card.textContent).toContain('Synthetic plan $20.50 per month');
    fireEvent.change(within(card).getByLabelText('Name'), { target: { value: ' Plan B ' } });
    fireEvent.change(within(card).getByLabelText('Price per month'), { target: { value: '9,99' } });
    fireEvent.change(within(card).getByLabelText('Currency'), { target: { value: 'eur' } });
    fireEvent.submit(card.querySelector('form')!);
    await screen.findByText('Plan B');
    click('Remove Synthetic plan');
    await waitFor(() => expect(screen.queryByText('Synthetic plan')).toBeNull());
    expect(focused()).toBe('Subscriptions');
    expect(stored).toEqual({
      ...synthetic.preferences, runInBackground: true, alertPercent: 80,
      subscriptions: [{ name: 'Plan B', currency: 'EUR', pricePerMonth: '9.99' }],
    });
  });
});

describe('cloud energy', () => {
  it('replaces the entry of the same model and needs a source', async () => {
    const other = { model: null, outputLow: '1', outputHigh: '2.50', inputLow: '0', inputHigh: '0', source: 'Synthetic paper' };
    let stored = { ...synthetic.preferences, energyAssumptions: [other, { ...other, model: 'synthetic-large' }] as object[] };
    service({
      get_preferences: () => stored,
      set_preferences: input => { stored = (input as unknown as { preferences: typeof stored }).preferences; return null; },
    });
    render(<App />);
    fireEvent.click(await screen.findByRole('button', { name: 'Rates' }));
    const card = screen.getByRole('region', { name: 'Cloud energy assumption' });
    expect(within(card).getByText('All other cloud models').parentElement!.textContent).toBe(
      'All other cloud models 1 to 2.5 Wh per 1,000 output tokensFrom: Synthetic paper');
    // Models on this computer are measured, so they are not offered.
    expect([...card.querySelectorAll('option')].map(o => o.value)).toEqual(['synthetic-code', 'synthetic-large']);
    const type = (label: RegExp, value: string) => fireEvent.change(within(card).getByLabelText(label), { target: { value } });
    type(/^Model/, 'synthetic-large');
    type(/^Output, low/, '0,3');
    type(/^Output, high/, '10');
    type(/^Input, low/, '0.10');
    expect((within(card).getByLabelText(/^Where/) as HTMLInputElement).required).toBe(true);
    type(/^Where/, ' My reading ');
    fireEvent.submit(card.querySelector('form')!);
    await within(card).findByText('From: My reading');
    expect(stored.energyAssumptions).toEqual([other, {
      model: 'synthetic-large', outputLow: '0.3', outputHigh: '10', inputLow: '0.10', inputHigh: '0.10', source: 'My reading',
    }]);
    expect(card.textContent).toContain('0.3 to 10 Wh per 1,000 output tokens, 0.1 Wh per 1,000 input tokens');
    click('Remove the assumption for all other cloud models');
    await waitFor(() => expect(stored.energyAssumptions.length).toBe(1));
    await waitFor(() => expect(focused()).toBe('Cloud energy assumption'));
    expect(stored.subscriptions).toEqual(synthetic.preferences.subscriptions);
  });
});

describe('numbers', () => {
  it('reads and adds amounts exactly', () => {
    expect(['20', '20.5', '0.000001', '999999.999999'].map(parseMicros)).toEqual([20_000_000n, 20_500_000n, 1n, 999_999_999_999n]);
    const cost = (nanoUsd: bigint | null, atLeast = 0) => ({ nanoUsd, priced: 1, atLeast, unpriced: 2 });
    expect(addCosts([])).toBeNull();
    expect(addCosts([null, null])).toBeNull();
    expect(addCosts([null, cost(null), cost(5n, 1), null, cost(6n)])).toEqual({ nanoUsd: 11n, priced: 3, atLeast: 1, unpriced: 6 });
    expect(addCloudEnergy([null, null])).toBeNull();
    expect([null, cost(null), cost(0n), cost(1_500n), cost(2_345_000_000n, 1)].map(listPrice)).toEqual([null, null, '$0.00', '$0.000002', 'at least $2.35']);
  });

  it('adds known values and counts unknown ones', () => {
    expect(addTotals([])).toEqual({ known: null, unknownEvents: 0 });
    expect(addTotals([{ known: null, unknownEvents: 2 }, { known: 0n, unknownEvents: 0 }])).toEqual({ known: 0n, unknownEvents: 2 });
    for (const bad of ['-1', '1.5', '', '1e3', 5, null]) expect(() => whole(bad)).toThrow();
  });

  it('rounds durations without hiding short ones', () => {
    expect([90, 5400, 7200, 780_000, 2_592_000].map(duration)).toEqual(['2 min', '1 h 30 min', '2 h', '216 h', '720 h']);
  });

  it('names window lengths exactly', () => {
    expect([15, 60, 90, 300, 1440, 10_080, null].map(windowLabel)).toEqual(
      ['15-minute window', '1-hour window', '90-minute window', '5-hour window', '1-day window', '7-day window', 'Current window']);
  });

  it('uses round axis steps that reach the highest value', () => {
    expect(ticks(0)).toEqual([0]);
    for (const max of [1, 7, 94, 1_000, 123_456, 9.9e9]) {
      const steps = ticks(max);
      expect(steps.at(-1)).toBeGreaterThanOrEqual(max);
      expect(steps.length).toBeGreaterThanOrEqual(3);
      expect(steps.length).toBeLessThanOrEqual(6);
    }
  });

  it('starts each bucket at local midnight and ends after today', () => {
    const edges = dayBoundaries(90, new Date(2026, 2, 30, 15));
    expect(edges.length).toBe(91);
    expect(edges.every(ms => new Date(ms).getHours() === 0)).toBe(true);
    expect(new Date(edges.at(-1)!)).toEqual(new Date(2026, 2, 31));
  });

  it('starts each month on its first day and ends after today', () => {
    const edges = monthBoundaries(12, new Date(2026, 1, 28, 15)).map(ms => new Date(ms));
    expect(edges.length).toBe(13);
    expect([edges[0], edges[10], edges[11], edges[12]]).toEqual(
      [new Date(2025, 2, 1), new Date(2026, 0, 1), new Date(2026, 1, 1), new Date(2026, 2, 1)]);
    // On the first and on a long day, no month is skipped or empty.
    for (const now of [new Date(2026, 6, 1), new Date(2026, 6, 31, 23, 59)]) {
      const all = monthBoundaries(12, now);
      expect(all.every((ms, i) => i === 0 || ms > all[i - 1])).toBe(true);
      expect(new Set(all.slice(0, -1).map(ms => new Date(ms).getMonth())).size).toBe(12);
    }
  });
});

describe('settings', () => {
  const open = async (replies: Replies = {}) => {
    service(replies);
    render(<App />);
    await screen.findByText('Tokens');
    click('Settings');
  };

  it('changes one choice and keeps the other', async () => {
    let stored = synthetic.preferences;
    await open({
      get_preferences: () => stored,
      set_preferences: input => { stored = (input as unknown as { preferences: typeof stored }).preferences; return null; },
    });
    const background = () => screen.getByRole('checkbox', { name: /keep collecting/i }) as HTMLInputElement;
    const level = () => screen.getByLabelText('Alert me at') as HTMLSelectElement;
    expect([background().checked, level().value]).toEqual([false, '']);
    fireEvent.click(background());
    await waitFor(() => expect(background().checked).toBe(true));
    fireEvent.change(level(), { target: { value: '80' } });
    await waitFor(() => expect(level().value).toBe('80'));
    expect(stored).toEqual({ ...synthetic.preferences, runInBackground: true, alertPercent: 80 });
    fireEvent.change(level(), { target: { value: '' } });
    await waitFor(() => expect(stored).toEqual({ ...synthetic.preferences, runInBackground: true }));
  });

  it.each([
    ['x86_64-pc-windows-msvc', /notification area of the taskbar/i],
    ['aarch64-apple-darwin', /menu bar/i],
    ['x86_64-unknown-linux-gnu', /start tokenmeter again/i],
  ])('says how to come back on %s', async (buildTarget, hint) => {
    await open({ get_app_status: () => ({ ...synthetic.status, buildTarget }) });
    await screen.findByText(hint);
  });

  it('never claims that a notification was seen', async () => {
    let refuse = false;
    await open({ send_test_notification: () => refuse ? Promise.reject('notification') : null });
    click('Send a test notification');
    await screen.findByText(/asked the system to show/i);
    refuse = true;
    click('Send a test notification');
    await screen.findByText(/did not accept the notification/i);
    expect(screen.queryByText(/asked the system to show/i)).toBeNull();
  });
});
