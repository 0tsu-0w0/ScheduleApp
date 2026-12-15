<script lang="ts">
  // Phone web app (issue #6): today's agenda, a month view and quick edits, against the
  // Google calendar that the desktop app syncs both ways. Setup → sign-in → calendar → app.
  import EventSheet from './EventSheet.svelte';
  import * as google from './lib/google';
  import { addDays, AuthError, ymd, type Calendar, type WebEvent } from './lib/google';
  import { demo } from './lib/demo';
  import { locale, t } from './lib/i18n';

  const GUIDE_URL = 'https://github.com/0tsu-0w0/ScheduleApp/blob/main/docs/web.md';
  const isDemo = new URLSearchParams(location.search).has('demo');
  const backend = isDemo ? demo : google;

  /** Read from localStorage, which may be unavailable (private mode). */
  function stored(key: string): string {
    try {
      return localStorage.getItem(key) ?? '';
    } catch {
      return '';
    }
  }
  function store(key: string, value: string) {
    try {
      if (value) localStorage.setItem(key, value);
      else localStorage.removeItem(key);
    } catch {
      /* not remembered; asked again next time */
    }
  }

  // ---- setup and sign-in
  let clientId = $state(import.meta.env.VITE_GOOGLE_CLIENT_ID || stored('sa.clientId'));
  let clientInput = $state('');
  let signedIn = $state(isDemo);
  let expired = $state(false);
  let calendars = $state<Calendar[]>([]);
  let calendarId = $state(isDemo ? 'demo' : stored('sa.calendar'));
  let busy = $state(false);
  let error = $state('');

  async function signIn() {
    busy = true;
    error = '';
    try {
      await google.signIn(clientId);
      signedIn = true;
      expired = false;
      calendars = await google.listCalendars();
      if (calendarId && !calendars.some((c) => c.id === calendarId)) calendarId = '';
      if (calendarId) await reload();
    } catch (e) {
      error = message(e);
    } finally {
      busy = false;
    }
  }

  function saveClientId() {
    clientId = clientInput.trim();
    store('sa.clientId', clientId);
  }

  function chooseCalendar(id: string) {
    calendarId = id;
    store('sa.calendar', id);
    void reload();
  }

  function signOut() {
    google.signOut();
    signedIn = false;
    events = [];
  }

  const message = (e: unknown) => (e instanceof Error ? e.message : String(e));

  // ---- data
  type Tab = 'today' | 'month' | 'settings';
  let tab = $state<Tab>('today');
  const todayStr = ymd(new Date());
  let monthCursor = $state(todayStr.slice(0, 8) + '01');
  let selected = $state(todayStr);
  let events = $state<WebEvent[]>([]);
  let loading = $state(false);
  let toast = $state('');

  /** Monday-free grid: Sunday first, 6 weeks covering the month. */
  const gridStart = $derived.by(() => {
    const [y, m] = monthCursor.split('-').map(Number);
    const first = new Date(y, m - 1, 1);
    return ymd(new Date(y, m - 1, 1 - first.getDay()));
  });
  const range = $derived.by((): [string, string] => {
    const fromMonth = gridStart;
    const toMonth = addDays(gridStart, 41);
    // Today's list looks two weeks ahead; load whichever span covers both views.
    const from = fromMonth < todayStr ? fromMonth : todayStr;
    const to = toMonth > addDays(todayStr, 13) ? toMonth : addDays(todayStr, 13);
    return [from, to];
  });

  async function reload() {
    if (!calendarId || !signedIn) return;
    loading = true;
    try {
      const [from, to] = range;
      events = await backend.listEvents(calendarId, from, to);
    } catch (e) {
      handle(e);
    } finally {
      loading = false;
    }
  }

  $effect(() => {
    range;
    void reload();
  });

  function handle(e: unknown) {
    if (e instanceof AuthError) {
      signedIn = false;
      expired = true;
    } else {
      showToast(message(e));
    }
  }

  let toastTimer: ReturnType<typeof setTimeout> | undefined;
  function showToast(text: string) {
    toast = text;
    clearTimeout(toastTimer);
    toastTimer = setTimeout(() => (toast = ''), 2600);
  }

  const covers = (e: WebEvent, day: string) => e.start.slice(0, 10) <= day && e.end.slice(0, 10) >= day;
  const onDay = (day: string) =>
    events.filter((e) => covers(e, day)).sort((a, b) => Number(b.allDay) - Number(a.allDay) || a.start.localeCompare(b.start));

  const fmtDay = (day: string, opts: Intl.DateTimeFormatOptions) => new Intl.DateTimeFormat(locale, opts).format(new Date(`${day}T00:00`));
  const weekdays = Array.from({ length: 7 }, (_, i) => new Intl.DateTimeFormat(locale, { weekday: 'narrow' }).format(new Date(2026, 1, 1 + i)));
  const timeOf = (s: string) => s.slice(11, 16);

  // ---- editing
  let editing = $state<WebEvent | null>(null);

  function newEvent(day = tab === 'month' ? selected : todayStr) {
    const now = new Date();
    const hour = day === todayStr ? Math.min(now.getHours() + 1, 22) : 9;
    const h = String(hour).padStart(2, '0');
    editing = { id: '', title: '', start: `${day}T${h}:00`, end: `${day}T${String(hour + 1).padStart(2, '0')}:00`, allDay: false, location: '', memo: '', recurring: false };
  }

  async function saveEvent(e: WebEvent) {
    const draft = { title: e.title || t('untitled'), start: e.start, end: e.end, allDay: e.allDay, location: e.location, memo: e.memo };
    try {
      if (e.id) await backend.updateEvent(calendarId, e.id, draft);
      else await backend.createEvent(calendarId, draft);
    } catch (err) {
      if (err instanceof AuthError) {
        editing = null;
        handle(err);
        return;
      }
      throw err;
    }
    editing = null;
    showToast(t('saved'));
    await reload();
  }

  async function deleteEvent(e: WebEvent) {
    try {
      await backend.deleteEvent(calendarId, e.id);
    } catch (err) {
      if (err instanceof AuthError) {
        editing = null;
        handle(err);
        return;
      }
      throw err;
    }
    editing = null;
    showToast(t('deleted'));
    await reload();
  }

  function stepMonth(dir: number) {
    const [y, m] = monthCursor.split('-').map(Number);
    monthCursor = ymd(new Date(y, m - 1 + dir, 1));
  }

  const agendaDays = $derived(Array.from({ length: 14 }, (_, i) => addDays(todayStr, i)).filter((d, i) => i === 0 || onDay(d).length));
  const calendarName = $derived(calendars.find((c) => c.id === calendarId)?.name ?? (isDemo ? 'Demo calendar' : ''));

  if (isDemo) void demo.listCalendars().then((c) => (calendars = c));
</script>

{#snippet eventRow(e: WebEvent)}
  <button class="event" onclick={() => (editing = e)}>
    <span class="time">{e.allDay ? t('allDay') : timeOf(e.start)}</span>
    <span class="info">
      <span class="name">{e.title || t('untitled')}</span>
      {#if !e.allDay}<span class="small muted">{timeOf(e.start)} – {timeOf(e.end)}{e.location ? ` · ${e.location}` : ''}</span>
      {:else if e.location}<span class="small muted">{e.location}</span>{/if}
    </span>
  </button>
{/snippet}

<div class="app">
  {#if !clientId && !isDemo}
    <main class="center">
      <h1 class="brand">ScheduleApp</h1>
      <p class="muted">{t('tagline')}</p>
      <section class="card stack">
        <h2>{t('setupTitle')}</h2>
        <p class="small muted">{t('setupBody')}</p>
        <input bind:value={clientInput} placeholder="xxxx.apps.googleusercontent.com" aria-label={t('clientId')} autocomplete="off" spellcheck="false" />
        <button class="btn primary" onclick={saveClientId} disabled={!clientInput.trim()}>{t('next')}</button>
        <a class="small" href={GUIDE_URL} target="_blank" rel="noreferrer">{t('setupGuide')}</a>
      </section>
    </main>
  {:else if !signedIn}
    <main class="center">
      <h1 class="brand">ScheduleApp</h1>
      <p class="muted">{t('tagline')}</p>
      <section class="card stack">
        {#if expired}<p class="small warn">{t('signedOut')}</p>{/if}
        <p class="small muted">{t('signInBody')}</p>
        <button class="btn primary" onclick={signIn} disabled={busy}>{t('signIn')}</button>
        {#if error}<p class="small warn">{error}</p>{/if}
      </section>
    </main>
  {:else if !calendarId}
    <main class="center">
      <section class="card stack">
        <h2>{t('pickCalendar')}</h2>
        <p class="small muted">{t('pickCalendarBody')}</p>
        {#each calendars as c (c.id)}
          <button class="pick" onclick={() => chooseCalendar(c.id)}>
            <span class="dot" style:background={c.color}></span>{c.name}
          </button>
        {/each}
      </section>
    </main>
  {:else}
    <header class="top">
      <div>
        <h1>{tab === 'today' ? t('today') : tab === 'month' ? fmtDay(monthCursor, { year: 'numeric', month: 'long' }) : t('settings')}</h1>
        {#if tab === 'today'}<p class="small muted">{fmtDay(todayStr, { month: 'long', day: 'numeric', weekday: 'long' })}</p>{/if}
      </div>
      {#if tab === 'month'}
        <div class="nav">
          <button class="icon" onclick={() => stepMonth(-1)} aria-label="‹">‹</button>
          <button class="icon" onclick={() => stepMonth(1)} aria-label="›">›</button>
        </div>
      {:else if tab === 'today'}
        <button class="icon" onclick={reload} aria-label={t('refresh')} class:spin={loading}>↻</button>
      {/if}
    </header>

    <main class="content">
      {#if tab === 'today'}
        {#each agendaDays as day (day)}
          <section class="day">
            {#if day !== todayStr}<h3 class="small muted">{fmtDay(day, { month: 'short', day: 'numeric', weekday: 'short' })}</h3>{/if}
            {#each onDay(day) as e (e.id + day)}{@render eventRow(e)}
            {:else}
              <p class="empty muted">{loading ? t('loading') : t('nothing')}</p>
            {/each}
          </section>
        {/each}
      {:else if tab === 'month'}
        <div class="grid" role="grid">
          {#each weekdays as w, i (i)}<div class="wd small muted">{w}</div>{/each}
          {#each Array.from({ length: 42 }, (_, i) => addDays(gridStart, i)) as day (day)}
            {@const n = onDay(day).length}
            <button
              class="cell"
              class:other={day.slice(0, 7) !== monthCursor.slice(0, 7)}
              class:today={day === todayStr}
              class:selected={day === selected}
              onclick={() => (selected = day)}
            >
              <span class="num">{Number(day.slice(8))}</span>
              <span class="dots">{#each Array.from({ length: Math.min(n, 3) }) as _, i (i)}<i></i>{/each}</span>
            </button>
          {/each}
        </div>
        <section class="day">
          <h3 class="small muted">{fmtDay(selected, { month: 'long', day: 'numeric', weekday: 'short' })}</h3>
          {#each onDay(selected) as e (e.id)}{@render eventRow(e)}
          {:else}
            <p class="empty muted">{t('nothing')}</p>
          {/each}
        </section>
      {:else}
        <section class="card stack">
          <span class="small muted">{t('calendar')}</span>
          <select value={calendarId} onchange={(e) => chooseCalendar(e.currentTarget.value)} disabled={isDemo}>
            {#each calendars as c (c.id)}<option value={c.id}>{c.name}</option>{/each}
          </select>
          {#if !isDemo}<button class="btn" onclick={signOut}>{t('signOut')}</button>{/if}
          {#if !import.meta.env.VITE_GOOGLE_CLIENT_ID && !isDemo}
            <button class="btn" onclick={() => { store('sa.clientId', ''); signOut(); clientId = ''; }}>{t('resetClient')}</button>
          {/if}
        </section>
        <section class="card stack">
          <h2>{t('aboutTitle')}</h2>
          <p class="small muted">{t('aboutBody')}</p>
          {#if calendarName}<p class="small muted">{t('calendar')}: {calendarName}</p>{/if}
        </section>
      {/if}
    </main>

    {#if tab !== 'settings'}
      <button class="fab" onclick={() => newEvent()} aria-label={t('newEvent')}>+</button>
    {/if}

    <nav class="tabs">
      {#each [['today', t('today')], ['month', t('month')], ['settings', t('settings')]] as [id, label] (id)}
        <button class:active={tab === id} onclick={() => (tab = id as Tab)}>{label}</button>
      {/each}
    </nav>
  {/if}

  {#if editing}
    <EventSheet event={editing} onsave={saveEvent} ondelete={deleteEvent} onclose={() => (editing = null)} />
  {/if}
  {#if toast}<div class="toast" role="status">{toast}</div>{/if}
</div>

<style>
  .app {
    min-height: 100dvh;
    padding: env(safe-area-inset-top) 0 0;
  }
  .center {
    max-width: 440px;
    margin: 0 auto;
    padding: 48px 16px;
    display: grid;
    gap: 12px;
  }
  .brand {
    margin: 0;
    font-size: 28px;
    letter-spacing: -0.02em;
  }
  h2 {
    margin: 0;
    font-size: 17px;
  }
  .stack {
    display: grid;
    gap: 12px;
  }
  .warn {
    color: var(--danger);
    margin: 0;
  }
  a {
    color: var(--primary);
  }
  .pick {
    display: flex;
    align-items: center;
    gap: 10px;
    min-height: 48px;
    padding: 0 12px;
    border-radius: 12px;
    background: var(--surface-2);
    text-align: left;
  }
  .dot {
    width: 12px;
    height: 12px;
    border-radius: 50%;
    flex: none;
  }
  .top {
    position: sticky;
    top: 0;
    z-index: 5;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    padding: 16px 16px 8px;
    background: var(--bg);
  }
  .top h1 {
    margin: 0;
    font-size: 24px;
  }
  .top p {
    margin: 0;
  }
  .nav {
    display: flex;
    gap: 4px;
  }
  .icon {
    width: 44px;
    height: 44px;
    border-radius: 50%;
    font-size: 22px;
    background: var(--surface);
    border: 1px solid var(--border);
  }
  .spin {
    animation: spin 1s linear infinite;
  }
  @keyframes spin {
    to {
      transform: rotate(360deg);
    }
  }
  .content {
    max-width: 640px;
    margin: 0 auto;
    padding: 4px 16px calc(var(--nav-h) + 96px + env(safe-area-inset-bottom));
    display: grid;
    gap: 16px;
  }
  .day {
    display: grid;
    gap: 8px;
  }
  .day h3 {
    margin: 4px 0 0;
    font-weight: 650;
  }
  .event {
    display: flex;
    gap: 12px;
    align-items: flex-start;
    width: 100%;
    padding: 12px 14px;
    border-radius: 14px;
    background: var(--surface);
    border: 1px solid var(--border);
    box-shadow: inset 4px 0 0 var(--primary);
    text-align: left;
  }
  .time {
    flex: none;
    width: 46px;
    font-variant-numeric: tabular-nums;
    font-weight: 650;
    font-size: 14px;
    padding-top: 2px;
  }
  .info {
    display: grid;
    min-width: 0;
  }
  .name {
    font-weight: 600;
    overflow-wrap: anywhere;
  }
  .empty {
    margin: 0;
    padding: 12px 2px;
  }
  .grid {
    display: grid;
    grid-template-columns: repeat(7, 1fr);
    gap: 4px;
  }
  .wd {
    text-align: center;
    padding: 4px 0;
  }
  .cell {
    aspect-ratio: 1 / 1.05;
    min-height: 44px;
    border-radius: 12px;
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 4px;
    background: var(--surface);
  }
  .cell.other {
    opacity: 0.4;
  }
  .cell.today .num {
    color: var(--primary);
    font-weight: 800;
  }
  .cell.selected {
    background: var(--primary);
    color: var(--primary-text);
  }
  .cell.selected .num {
    color: inherit;
  }
  .dots {
    display: flex;
    gap: 3px;
    height: 5px;
  }
  .dots i {
    width: 5px;
    height: 5px;
    border-radius: 50%;
    background: var(--primary);
  }
  .cell.selected .dots i {
    background: var(--primary-text);
  }
  .fab {
    position: fixed;
    right: 20px;
    bottom: calc(var(--nav-h) + 20px + env(safe-area-inset-bottom));
    z-index: 6;
    width: 60px;
    height: 60px;
    border-radius: 50%;
    background: var(--primary);
    color: var(--primary-text);
    font-size: 32px;
    line-height: 1;
    box-shadow: 0 8px 24px rgba(108, 99, 255, 0.35);
  }
  .tabs {
    position: fixed;
    left: 0;
    right: 0;
    bottom: 0;
    z-index: 6;
    display: grid;
    grid-template-columns: repeat(3, 1fr);
    height: calc(var(--nav-h) + env(safe-area-inset-bottom));
    padding-bottom: env(safe-area-inset-bottom);
    background: var(--surface);
    border-top: 1px solid var(--border);
  }
  .tabs button {
    font-weight: 600;
    color: var(--muted);
  }
  .tabs button.active {
    color: var(--primary);
  }
  .toast {
    position: fixed;
    left: 50%;
    bottom: calc(var(--nav-h) + 96px + env(safe-area-inset-bottom));
    transform: translateX(-50%);
    z-index: 30;
    max-width: calc(100% - 32px);
    padding: 10px 16px;
    border-radius: 999px;
    background: var(--text);
    color: var(--bg);
    font-size: 14px;
  }
</style>
