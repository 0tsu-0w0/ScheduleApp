// Google sign-in (Google Identity Services, token flow) and the Calendar API, straight from
// the browser. There is no server: the access token lives only in memory and expires after
// about an hour, after which the user signs in again with one tap.

const GIS_SRC = 'https://accounts.google.com/gsi/client';
const API = 'https://www.googleapis.com/calendar/v3';
/** Change events, and list calendars to choose one. Nothing else. */
const SCOPES = [
  'https://www.googleapis.com/auth/calendar.events',
  'https://www.googleapis.com/auth/calendar.calendarlist.readonly',
].join(' ');

/** Thrown when the sign-in is missing or expired. */
export class AuthError extends Error {}

let token: { value: string; expires: number } | null = null;
let loading: Promise<void> | null = null;

function loadGis(): Promise<void> {
  loading ??= new Promise((resolve, reject) => {
    const s = document.createElement('script');
    s.src = GIS_SRC;
    s.async = true;
    s.onload = () => resolve();
    s.onerror = () => {
      loading = null;
      reject(new Error('Could not load Google sign-in.'));
    };
    document.head.appendChild(s);
  });
  return loading;
}

export const signedIn = () => !!token && Date.now() < token.expires;

/** Opens Google's sign-in popup (must run from a tap). `prompt: ''` skips the consent screen when possible. */
export async function signIn(clientId: string, prompt: '' | 'consent' = ''): Promise<void> {
  await loadGis();
  await new Promise<void>((resolve, reject) => {
    const client = google.accounts.oauth2.initTokenClient({
      client_id: clientId,
      scope: SCOPES,
      callback: (r) => {
        if (r.error || !r.access_token) return reject(new Error(r.error_description || r.error || 'Sign-in failed.'));
        token = { value: r.access_token, expires: Date.now() + (Number(r.expires_in) - 60) * 1000 };
        resolve();
      },
      error_callback: (e) => reject(new Error(e.message || e.type || 'Sign-in was closed.')),
    });
    client.requestAccessToken({ prompt });
  });
}

export function signOut() {
  if (token && typeof google !== 'undefined') google.accounts.oauth2.revoke(token.value, () => {});
  token = null;
}

async function call<T>(path: string, init: RequestInit = {}): Promise<T> {
  if (!signedIn()) throw new AuthError('Signed out');
  const res = await fetch(API + path, {
    ...init,
    headers: { Authorization: `Bearer ${token!.value}`, 'Content-Type': 'application/json', ...init.headers },
  });
  if (res.status === 401) {
    token = null;
    throw new AuthError('Signed out');
  }
  if (res.status === 204) return undefined as T;
  const body = await res.json().catch(() => ({}));
  if (!res.ok) throw new Error(body?.error?.message ?? `Google returned ${res.status}`);
  return body as T;
}

// ---- calendars and events -----------------------------------------------------------

export interface Calendar {
  id: string;
  name: string;
  color: string;
  primary: boolean;
}

/** Calendars the account can add events to. */
export async function listCalendars(): Promise<Calendar[]> {
  const out: Calendar[] = [];
  let page = '';
  do {
    const r = await call<{ items?: any[]; nextPageToken?: string }>(
      `/users/me/calendarList?minAccessRole=writer&maxResults=250${page ? `&pageToken=${page}` : ''}`,
    );
    for (const c of r.items ?? []) {
      out.push({ id: c.id, name: c.summaryOverride ?? c.summary ?? c.id, color: c.backgroundColor ?? '#6c63ff', primary: !!c.primary });
    }
    page = r.nextPageToken ?? '';
  } while (page);
  return out.sort((a, b) => Number(b.primary) - Number(a.primary) || a.name.localeCompare(b.name));
}

/** An event as the app shows it. Times are local, `YYYY-MM-DDTHH:MM`; all-day `end` is the last day. */
export interface WebEvent {
  id: string;
  title: string;
  start: string;
  end: string;
  allDay: boolean;
  location: string;
  memo: string;
  /** One occurrence of a repeating event: editing changes this occurrence only. */
  recurring: boolean;
}

const pad = (n: number) => String(n).padStart(2, '0');
export const ymd = (d: Date) => `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
const local = (d: Date) => `${ymd(d)}T${pad(d.getHours())}:${pad(d.getMinutes())}`;

export function addDays(day: string, n: number): string {
  const [y, m, d] = day.split('-').map(Number);
  return ymd(new Date(y, m - 1, d + n));
}

export function fromGoogle(e: any): WebEvent | null {
  if (e.status === 'cancelled' || !e.start || !e.end) return null;
  const allDay = !!e.start.date;
  const start = allDay ? `${e.start.date}T00:00` : local(new Date(e.start.dateTime));
  // Google's all-day end is exclusive; the app keeps the last day.
  const end = allDay ? `${addDays(e.end.date, -1)}T00:00` : local(new Date(e.end.dateTime));
  return {
    id: e.id,
    title: e.summary ?? '',
    start,
    end: end < start ? start : end,
    allDay,
    location: e.location ?? '',
    memo: e.description ?? '',
    recurring: !!e.recurringEventId,
  };
}

/** The request body for an event (insert or patch). */
export function toGoogle(e: Omit<WebEvent, 'id' | 'recurring'>) {
  const timeZone = Intl.DateTimeFormat().resolvedOptions().timeZone;
  const at = (s: string) => ({ dateTime: new Date(s).toISOString(), timeZone });
  return {
    summary: e.title,
    location: e.location,
    description: e.memo,
    start: e.allDay ? { date: e.start.slice(0, 10) } : at(e.start),
    end: e.allDay ? { date: addDays(e.end.slice(0, 10), 1) } : at(e.end),
  };
}

const enc = encodeURIComponent;

/** Events touching `from..to` (dates, inclusive), repeating ones expanded. */
export async function listEvents(calendarId: string, from: string, to: string): Promise<WebEvent[]> {
  const timeMin = new Date(`${from}T00:00`).toISOString();
  const timeMax = new Date(`${addDays(to, 1)}T00:00`).toISOString();
  const out: WebEvent[] = [];
  let page = '';
  do {
    const q = `singleEvents=true&orderBy=startTime&maxResults=2500&timeMin=${enc(timeMin)}&timeMax=${enc(timeMax)}`;
    const r = await call<{ items?: any[]; nextPageToken?: string }>(
      `/calendars/${enc(calendarId)}/events?${q}${page ? `&pageToken=${page}` : ''}`,
    );
    for (const item of r.items ?? []) {
      const e = fromGoogle(item);
      if (e) out.push(e);
    }
    page = r.nextPageToken ?? '';
  } while (page);
  return out;
}

export const createEvent = (calendarId: string, e: Omit<WebEvent, 'id' | 'recurring'>) =>
  call(`/calendars/${enc(calendarId)}/events`, { method: 'POST', body: JSON.stringify(toGoogle(e)) });

export const updateEvent = (calendarId: string, id: string, e: Omit<WebEvent, 'id' | 'recurring'>) =>
  call(`/calendars/${enc(calendarId)}/events/${enc(id)}`, { method: 'PATCH', body: JSON.stringify(toGoogle(e)) });

export const deleteEvent = (calendarId: string, id: string) =>
  call(`/calendars/${enc(calendarId)}/events/${enc(id)}`, { method: 'DELETE' });
