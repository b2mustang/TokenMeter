import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { invoke, isTauri } from '@tauri-apps/api/core';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { App } from './App';
import type { AppStatus } from './lib/desktop';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(), isTauri: vi.fn() }));

const syntheticStatus: AppStatus = {
  appName: 'TokenMeter',
  version: '0.0.0-test',
  buildTarget: 'synthetic-target',
  providerStatus: 'notConfigured',
};

beforeEach(() => {
  vi.resetAllMocks();
  vi.mocked(isTauri).mockReturnValue(true);
});
afterEach(cleanup);

describe('desktop status', () => {
  it('waits for native status before displaying any provider state', () => {
    vi.mocked(invoke).mockReturnValue(new Promise(() => {}));
    render(<App />);
    expect(screen.getByRole('status').textContent).toContain('Reading desktop status');
    expect(screen.queryByText('Not configured')).toBeNull();
  });

  it('renders the typed reply from the argument-free status command', async () => {
    vi.mocked(invoke).mockResolvedValue(syntheticStatus);
    render(<App />);
    await screen.findByText(syntheticStatus.buildTarget);
    expect(screen.getByText(syntheticStatus.version)).toBeDefined();
    expect(screen.getByText('Not configured')).toBeDefined();
    expect(invoke).toHaveBeenCalledWith('get_app_status');
  });

  it('explains a missing desktop bridge without invoking it', async () => {
    vi.mocked(isTauri).mockReturnValue(false);
    render(<App />);
    await screen.findByText(/desktop connection unavailable/i);
    expect(invoke).not.toHaveBeenCalled();
    expect(screen.queryByText('Not configured')).toBeNull();
  });

  it('can retry after an IPC failure without exposing the raw error', async () => {
    vi.mocked(invoke).mockRejectedValueOnce(new Error('synthetic-private-detail')).mockResolvedValueOnce(syntheticStatus);
    render(<App />);
    await screen.findByText(/could not read desktop status/i);
    expect(screen.queryByText(/synthetic-private-detail/)).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: 'Refresh status' }));
    await screen.findByText(syntheticStatus.buildTarget);
    expect(invoke).toHaveBeenCalledTimes(2);
  });

  it('rejects an unknown native provider state', async () => {
    vi.mocked(invoke).mockResolvedValue({ ...syntheticStatus, providerStatus: 'invented' });
    render(<App />);
    await screen.findByText(/could not read desktop status/i);
    expect(screen.queryByText('Not configured')).toBeNull();
  });
});
