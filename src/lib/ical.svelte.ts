// Google Calendar through iCal addresses: shared status and the auto-refresh timer.
// Nothing runs until an address is added in Settings (see src-tauri/src/ical.rs).
import { api, type IcalConfig } from './api';
import { MIN_INTERVAL_MIN } from './gcal.svelte';
import { data } from './state.svelte';

export const ical = $state({ config: null as IcalConfig | null, syncing: false });

let timer: ReturnType<typeof setInterval> | undefined;

/** Stores a fresh config, reloads the calendar views and re-arms the timer. */
export function setIcal(config: IcalConfig) {
  ical.config = config;
  data.version++;
  schedule();
}

function schedule() {
  clearInterval(timer);
  if (!ical.config?.calendars.length) return;
  timer = setInterval(syncIcal, Math.max(MIN_INTERVAL_MIN, ical.config.interval_min) * 60_000);
}

export async function syncIcal() {
  if (ical.syncing || !ical.config?.calendars.length) return;
  ical.syncing = true;
  try {
    setIcal(await api.icalSync());
  } catch {
    // Failures are recorded per calendar; a rejected call means the app is closing.
  } finally {
    ical.syncing = false;
  }
}

/** Called once at startup: refreshes right away when calendars exist, then on the interval. */
export async function initIcal() {
  try {
    ical.config = await api.icalStatus();
  } catch {
    return;
  }
  schedule();
  void syncIcal();
}
