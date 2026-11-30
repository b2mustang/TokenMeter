import { invoke, isTauri } from '@tauri-apps/api/core';

export interface AppStatus {
  appName: 'TokenMeter';
  version: string;
  buildTarget: string;
  providerStatus: 'notConfigured';
}

function isAppStatus(value: unknown): value is AppStatus {
  if (!value || typeof value !== 'object') return false;
  return 'appName' in value && value.appName === 'TokenMeter'
    && 'version' in value && typeof value.version === 'string' && value.version.length > 0
    && 'buildTarget' in value && typeof value.buildTarget === 'string' && value.buildTarget.length > 0
    && 'providerStatus' in value && value.providerStatus === 'notConfigured';
}

export async function getAppStatus(): Promise<AppStatus | null> {
  if (!isTauri()) return null;
  const response = await invoke<unknown>('get_app_status');
  if (!isAppStatus(response)) throw new Error('Invalid application status');
  return response;
}
