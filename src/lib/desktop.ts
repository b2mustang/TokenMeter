import { invoke, isTauri } from '@tauri-apps/api/core';
import { count, flag, instant, list, nullable, oneOf, record, text, whole, type Check, type Shape } from './shape';

export { isTauri };

const sourceName = oneOf('claudeHistory', 'claudeQuota', 'codexHistory', 'codexQuota', 'ollama', 'lmStudio', 'telemetry');
const problem = oneOf('profile', 'secretStore', 'inUse', 'storage', 'busy', 'random', 'invalidInput', 'notRunning', 'rateOrder', 'export', 'notification',
  'reportFolder', 'reportCode', 'reportServer', 'reportCertificate', 'reportKey', 'reportAnswer');

const appStatus = record({ appName: oneOf('TokenMeter'), version: text, buildTarget: text });

const quotaWindow = record({
  availability: oneOf('available', 'partial', 'unavailable'),
  /** Percentage points times 10,000. */
  used_scale4: nullable(count),
  reset_at_ms: nullable(instant),
  received_at_ms: instant,
  stale: flag,
});

const sourceView = record({
  name: sourceName,
  state: oneOf('off', 'active', 'importing', 'paused', 'folderMissing', 'toolMissing', 'unsupported', 'error'),
  lastSuccessMs: nullable(instant),
  filesRemaining: count,
  filesFailed: count,
 
  filesWithoutUsage: count,
  linesRejected: count,
  linesOversized: count,
  gateway: nullable(record({
    running: flag, address: text, runtime: text,
    refused: count, unread: count, unreachable: count, lost: count,
  })),
  quota: nullable(record({
    command: nullable(text),
    reading: nullable(record({ five_hour: nullable(quotaWindow), seven_day: nullable(quotaWindow) })),
  })),
  limits: list(record({
    limit: text, name: nullable(text), windowMinutes: nullable(count), usedScale4: count,
    resetAtMs: nullable(instant), receivedAtMs: instant, stale: flag,
  })),
  sensors: list(record({ component: text, powerMilliwatts: nullable(count), readable: flag })),
});

const overview = record({
  problem: nullable(problem), paused: flag, task: nullable(record({ name: text, startedMs: instant })), sources: list(sourceView),
});

const total = record({ known: nullable(whole), unknownEvents: count });
/** At published API list prices. Null for a model that ran on this computer. */
const listCost = nullable(record({ nanoUsd: nullable(whole), priced: count, atLeast: count, unpriced: count }));
/** By the user's own assumption. Null for a model on this computer, or without any assumption. */
const cloudEnergy = nullable(record({
  lowNanowattHours: whole, highNanowattHours: whole, estimated: count, leftOut: count,
  costs: list(record({ currency: text, lowMicros: whole, highMicros: whole })), withoutRate: count,
}));
const usageFields = {
  source: sourceName, model: nullable(text), bucket: nullable(count),
  requests: count, incomplete: count, excluded: count,
  input: total, output: total, cacheRead: total, cacheWrite: total, reasoning: total, total,
  listCost, cloudEnergy,
};
const usageRow = record(usageFields);
const usage = record({ boundaries: list(instant), pricesCheckedOn: text, rows: list(usageRow) });

const energy = list(record({
  sensor: count, group: count, kind: text, bucket: count,
  microwattHours: whole, coveredSeconds: count,
  costs: list(record({ currency: text, micros: whole })),
  unpricedMicrowattHours: whole,
}));

/** What was recorded on this computer between the start and the stop. */
const tasks = list(record({
  id: text, name: text, running: flag, startedMs: instant, stoppedMs: nullable(instant),
  periods: count, seconds: count, rows: list(usageRow), energy,
}));

const reporting = record({
  folder: nullable(text), server: nullable(record({ address: text, reader: flag })), name: text, enabled: flag, includeTasks: flag,
  writtenMs: nullable(instant), problem: nullable(problem),
});
const companyRow = record({ ...usageFields, task: nullable(text) });
const company = record({
  fromDay: text, unreadable: count,
  people: list(record({ name: text, computers: count, modelServer: flag, reportedAtMs: instant, rows: list(companyRow) })),
});

const rates = list(record({
  series: oneOf('local', 'cloud'), currency: text, microsPerKwh: whole, fromMs: instant,
  taxes: oneOf('included', 'excluded', 'unknown'),
}));

const subscription = record({ name: text, currency: text, pricePerMonth: text });
const energyAssumption = record({ model: nullable(text), outputLow: text, outputHigh: text, inputLow: text, inputHigh: text, source: text });
const preferences = record({
  runInBackground: flag, alertPercent: nullable(count), subscriptions: list(subscription), energyAssumptions: list(energyAssumption),
});

export type AppStatus = Shape<typeof appStatus>;
export type SourceName = Shape<typeof sourceName>;
export type Problem = Shape<typeof problem>;
export type Overview = Shape<typeof overview>;
export type SourceView = Shape<typeof sourceView>;
export type QuotaWindow = Shape<typeof quotaWindow>;
export type Total = Shape<typeof total>;
export type ListCost = Shape<typeof listCost>;
export type CloudEnergy = Shape<typeof cloudEnergy>;
export type UsageRow = Shape<typeof usageRow>;
export type Usage = Shape<typeof usage>;
export type Energy = Shape<typeof energy>[number];
export type Task = Shape<typeof tasks>[number];
export type Reporting = Shape<typeof reporting>;
export type Company = Shape<typeof company>;
export type CompanyRow = Shape<typeof companyRow>;
export type Rate = Shape<typeof rates>[number];
export type Preferences = Shape<typeof preferences>;
export type Subscription = Shape<typeof subscription>;
export type EnergyAssumption = Shape<typeof energyAssumption>;
export interface RateInput {
  series: Rate['series'];
  currency: string;
  pricePerKwh: string;
  taxes: Rate['taxes'];
  fromMs: number | null;
}

/** A failed command with its fixed code, or null when the reply made no sense. */
export class DesktopError extends Error {
  constructor(readonly problem: Problem | null) {
    super('The desktop command failed');
  }
}

async function call<T>(command: string, check: Check<T>, input?: Record<string, unknown>): Promise<T> {
  let reply: unknown;
  try {
    reply = await (input ? invoke<unknown>(command, input) : invoke<unknown>(command));
  } catch (error) {
    let known: Problem | null = null;
    try { known = problem(error); } catch { /* Never show or keep an unexpected error text. */ }
    throw new DesktopError(known);
  }
  try {
    return check(reply);
  } catch {
    throw new DesktopError(null);
  }
}
const nothing: Check<void> = () => undefined;

export const getAppStatus = () => call('get_app_status', appStatus);
export const getOverview = () => call('get_overview', overview);
export const getUsage = (boundaries: number[]) => call('get_usage', usage, { boundaries });
export const getEnergy = (boundaries: number[]) => call('get_energy', energy, { boundaries });
export const getRates = () => call('get_rates', rates);
export const getGatewayToken = (source: SourceName) => call('get_gateway_token', text, { source });
export const setSourceEnabled = (source: SourceName, enabled: boolean) => call('set_source_enabled', nothing, { source, enabled });
export const setPaused = (paused: boolean) => call('set_paused', nothing, { paused });
export const refreshSources = () => call('refresh_sources', nothing);
export const setRate = (rate: RateInput) => call('set_rate', nothing, { rate });
export const exportUsage = (format: 'csv' | 'json', boundaries: number[]) => call('export_usage', text, { format, boundaries });
export const getTasks = () => call('get_tasks', tasks);
export const startTask = (name: string) => call('start_task', nothing, { name });
export const stopTask = () => call('stop_task', nothing);
export const deleteTask = (task: string) => call('delete_task', nothing, { task });
export const exportTasks = (format: 'csv' | 'json') => call('export_tasks', text, { format });
export const getReporting = () => call('get_reporting', reporting);
/** False if the user closed the dialog without a choice. */
export const chooseReportFolder = () => call('choose_report_folder', flag);
/** Connects with the code from the server's administrator, and resolves to the name that belongs to it. */
export const setReportServer = (code: string) => call('set_report_server', text, { code });
export const forgetReportTarget = () => call('forget_report_target', nothing);
export const setReporting = (enabled: boolean, name: string, includeTasks: boolean) => call('set_reporting', nothing, { enabled, name, includeTasks });
export const getCompanyReport = (days: number) => call('get_company_report', company, { days });
export const exportCompanyReport = (format: 'csv' | 'json', days: number) => call('export_company_report', text, { format, days });
export const getPreferences = () => call('get_preferences', preferences);
export const setPreferences = (preferences: Preferences) => call('set_preferences', nothing, { preferences });
export const sendTestNotification = () => call('send_test_notification', nothing);
export const deleteHistory = (source: SourceName) => call('delete_history', count, { source });
