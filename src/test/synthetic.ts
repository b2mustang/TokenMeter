/** Invented replies in the exact form of the native service. For tests only. */
const total = (known: number | null, unknownEvents = 0) => ({ known: known === null ? null : String(known), unknownEvents });

const off = (name: string) => ({
  name, state: 'off', lastSuccessMs: null as number | null, filesRemaining: 0, filesFailed: 0,
  filesWithoutUsage: 0, linesRejected: 0, linesOversized: 0, gateway: null as object | null,
  quota: null as object | null, limits: [] as object[], sensors: [] as object[],
});

const names = ['claudeHistory', 'claudeQuota', 'codexHistory', 'codexQuota', 'ollama', 'lmStudio', 'telemetry'];

export const emptyOverview = () => ({
  problem: null as string | null, paused: false, task: null as { name: string; startedMs: number } | null, sources: names.map(off),
});

export function busyOverview(now = Date.now()) {
  const overview = emptyOverview();
  const [claude, quota, codex, codexQuota, ollama, , telemetry] = overview.sources;
  Object.assign(claude, { state: 'active', lastSuccessMs: now - 20_000, linesOversized: 1 });
  Object.assign(codex, { state: 'importing', lastSuccessMs: now, filesRemaining: 12, filesWithoutUsage: 2 });
  Object.assign(ollama, {
    state: 'active',
    gateway: { running: true, address: 'http://127.0.0.1:50123', runtime: 'http://127.0.0.1:11434', refused: 1, unread: 0, unreachable: 2, lost: 0 },
  });
  Object.assign(quota, {
    state: 'active', lastSuccessMs: now,
    quota: {
      command: "'C:/Synthetic/tokenmeter-claude.exe' capture 'C:/Synthetic/data' 'synthetic-id'",
      reading: {
        five_hour: { availability: 'available', used_scale4: 125_000, reset_at_ms: now + 7_200_000, received_at_ms: now - 180_000, stale: false },
        seven_day: { availability: 'available', used_scale4: 634_000, reset_at_ms: now + 259_200_000, received_at_ms: now - 180_000, stale: true },
      },
    },
  });
  const limit = (windowMinutes: number, usedScale4: number, reset: number, name: string | null = null) => ({
    limit: name ? 'codex_other' : 'codex', name, windowMinutes, usedScale4, resetAtMs: now + reset, receivedAtMs: now - 60_000, stale: false,
  });
  Object.assign(codexQuota, {
    state: 'active', lastSuccessMs: now - 60_000,
    limits: [limit(300, 310_000, 5_400_000), limit(10_080, 780_000, 180_000_000), limit(60, 0, 900_000, 'Synthetic limit')],
  });
  Object.assign(telemetry, { state: 'active', lastSuccessMs: now, sensors: [{ component: 'nvidia_board', powerMilliwatts: 21_300, readable: true }] });
  return overview;
}

function row(source: string, model: string | null, bucket: number | null, requests: number, input: number, output: number) {
  return {
    source, model, bucket, requests, incomplete: 0, excluded: 0,
    input: total(input), output: total(output), cacheRead: total(Math.round(input * 0.7)),
    cacheWrite: total(source === 'ollama' ? null : Math.round(input * 0.1), source === 'ollama' ? requests : 0),
    reasoning: total(source === 'codexHistory' ? Math.round(output * 0.4) : null, source === 'codexHistory' ? 0 : requests),
    total: total(input + output),
    // An invented price. Synthetic models have none.
    listCost: source === 'ollama' ? null : {
      nanoUsd: String(input * 2_000 + output * 10_000), priced: requests, atLeast: source === 'codexHistory' ? 2 : 0, unpriced: 0,
    },
    cloudEnergy: null as object | null,
  };
}

export function usage(boundaries: number[]) {
  const rows = boundaries.slice(1).flatMap((_, bucket) => {
    const wave = Math.abs(Math.sin(bucket * 1.7));
    if (bucket % 7 === 5) return [];
    return [
      row('claudeHistory', 'synthetic-large', bucket, 40 + bucket, Math.round(900_000 * wave) + 50_000, 21_000),
      row('codexHistory', 'synthetic-code', bucket, 12, Math.round(400_000 * wave) + 9_000, 14_000),
      ...(bucket % 3 ? [row('ollama', 'synthetic-local:8b', bucket, 5, Math.round(160_000 * wave) + 1_000, 6_000)] : []),
    ];
  });
  return { boundaries, pricesCheckedOn: '2026-01-05', rows: [...rows, row('claudeHistory', 'synthetic-large', null, 3, 100, 5)] };
}

export const energy = (boundaries: number[]) => boundaries.slice(1).flatMap((_, bucket) => bucket % 7 === 5 ? [] : [{
  sensor: 0, group: 0, kind: 'gpu', bucket, microwattHours: String(180_000_000 + bucket * 9_000_000),
  coveredSeconds: 30_000, costs: [{ currency: 'USD', micros: String(27_000 + bucket * 1350) }], unpricedMicrowattHours: '0',
}]);

export function tasks(now = Date.now()) {
  const hour = 3_600_000;
  return [
    {
      id: 'synthetic-task-1', name: 'Fix the login page', running: true, startedMs: now - 26 * hour, stoppedMs: null as number | null,
      periods: 2, seconds: 5_400,
      rows: [row('claudeHistory', 'synthetic-large', 0, 31, 812_000, 24_000), row('ollama', 'synthetic-local:8b', 0, 4, 9_000, 1_200)],
      energy: energy([0, 1]).map(e => ({ ...e, microwattHours: '41000000', coveredSeconds: 5_100 })),
    },
    { id: 'synthetic-task-2', name: 'Write the report', running: false, startedMs: now - 80 * hour, stoppedMs: now - 78 * hour, periods: 1, seconds: 7_200, rows: [], energy: [] },
  ];
}

export const reporting = {
  folder: null as string | null, server: null as { address: string; reader: boolean } | null, name: '', enabled: false, includeTasks: false,
  writtenMs: null as number | null, problem: null,
};

export function company(now = Date.now()) {
  const task = (name: string | null, usage: ReturnType<typeof row>) => ({ ...usage, task: name });
  return {
    fromDay: '2026-01-01', unreadable: 0,
    people: [
      { name: 'Alex Example', computers: 1, modelServer: false, reportedAtMs: now - 600_000, rows: [task(null, row('codexHistory', 'synthetic-code', 0, 12, 300_000, 9_000))] },
      {
        name: 'Dana Example', computers: 2, modelServer: true, reportedAtMs: now - 7_200_000,
        rows: [
          task(null, row('claudeHistory', 'synthetic-large', 0, 20, 500_000, 20_000)),
          task('Fix the login page', row('claudeHistory', 'synthetic-large', 0, 10, 100_000, 5_000)),
          task('Fix the login page', row('ollama', 'synthetic-local:8b', 0, 4, 9_000, 1_000)),
        ],
      },
      { name: 'Kim Example', computers: 1, modelServer: false, reportedAtMs: now - 86_400_000, rows: [] },
    ],
  };
}

export const rates = [
  { series: 'local', currency: 'USD', microsPerKwh: '150000', fromMs: Date.UTC(2026, 0, 5), taxes: 'included' },
];
export const preferences = {
  runInBackground: false, alertPercent: null as number | null,
  subscriptions: [{ name: 'Synthetic plan', currency: 'USD', pricePerMonth: '20.50' }],
  energyAssumptions: [] as object[],
};
export const status = { appName: 'TokenMeter', version: '0.0.0-test', buildTarget: 'synthetic-target' };
