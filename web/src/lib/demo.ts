// Sample data for `?demo`: lets the page be tried (and tested) without a Google account.
import { addDays, ymd, type Calendar, type WebEvent } from './google';

type Draft = Omit<WebEvent, 'id' | 'recurring'>;

const today = ymd(new Date());
let next = 1;
const make = (title: string, day: string, from: string, to: string, extra: Partial<WebEvent> = {}): WebEvent => ({
  id: `demo${next++}`,
  title,
  start: `${day}T${from}`,
  end: `${day}T${to}`,
  allDay: false,
  location: '',
  memo: '',
  recurring: false,
  ...extra,
});

let events: WebEvent[] = [
  make('Morning run', today, '07:00', '07:45', { recurring: true }),
  make('Team lunch', today, '12:00', '13:00', { location: 'Shibuya' }),
  make('Dentist', addDays(today, 1), '16:00', '17:00'),
  { ...make('Trip', addDays(today, 3), '00:00', '00:00'), allDay: true, end: `${addDays(today, 5)}T00:00` },
  make('Review', addDays(today, 9), '10:00', '11:30', { memo: 'Bring the slides' }),
];

export const demo = {
  async listCalendars(): Promise<Calendar[]> {
    return [{ id: 'demo', name: 'Demo calendar', color: '#039be5', primary: true }];
  },
  async listEvents(_cal: string, from: string, to: string): Promise<WebEvent[]> {
    return events
      .filter((e) => e.start.slice(0, 10) <= to && e.end.slice(0, 10) >= from)
      .sort((a, b) => Number(b.allDay) - Number(a.allDay) || a.start.localeCompare(b.start));
  },
  async createEvent(_cal: string, e: Draft) {
    events.push({ ...e, id: `demo${next++}`, recurring: false });
  },
  async updateEvent(_cal: string, id: string, e: Draft) {
    events = events.map((x) => (x.id === id ? { ...x, ...e } : x));
  },
  async deleteEvent(_cal: string, id: string) {
    events = events.filter((x) => x.id !== id);
  },
};
