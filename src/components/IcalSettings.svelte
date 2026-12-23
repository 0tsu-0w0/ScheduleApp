<script lang="ts">
  // Settings → Google Calendar by iCal address: read-only import without an OAuth client.
  import { openUrl } from '@tauri-apps/plugin-opener';
  import { ExternalLink, Link, LoaderCircle, Plus, RefreshCw, Trash, TriangleAlert } from '@lucide/svelte';
  import { api, type GcalReminder, type IcalCalendar, type IcalConfig } from '../lib/api';
  import { fromHex, hex } from '../lib/colors';
  import { fmtTs } from '../lib/dates';
  import { INTERVALS } from '../lib/gcal.svelte';
  import { ical, setIcal, syncIcal } from '../lib/ical.svelte';
  import { t } from '../lib/i18n.svelte';
  import { reminderLabel } from '../lib/reminders';
  import { toast } from '../lib/state.svelte';

  const GOOGLE_SETTINGS = 'https://calendar.google.com/calendar/r/settings';

  let url = $state('');
  /** Calendar that gets a new address instead of adding one. */
  let replacing = $state<string | null>(null);
  let removing = $state<string | null>(null);
  let busy = $state(false);
  let adding = $state(false);

  $effect(() => {
    if (!ical.config) api.icalStatus().then((c) => (ical.config = c)).catch(() => {});
  });

  const config = $derived(ical.config);
  const replacingName = $derived(config?.calendars.find((c) => c.id === replacing)?.name);

  /** Backend error codes, see src-tauri/src/ical.rs. */
  const CODES = ['bad_url', 'duplicate', 'not_found', 'not_calendar', 'missing_url'] as const;
  const message = (e: unknown) => {
    const code = CODES.find((c) => String(e) === `ical_${c}`);
    return code ? t(`ical.error.${code}`) : String(e);
  };

  async function act(p: () => Promise<IcalConfig>): Promise<boolean> {
    busy = true;
    try {
      setIcal(await p());
      return true;
    } catch (e) {
      toast(message(e), 'error');
      return false;
    } finally {
      busy = false;
    }
  }

  async function add() {
    adding = true;
    if (await act(() => api.icalAdd(url, replacing))) {
      url = '';
      replacing = null;
      toast(t('ical.added'), 'success');
    }
    adding = false;
  }

  function save(change: Partial<Pick<IcalConfig, 'calendars' | 'interval_min' | 'reminder'>>) {
    if (!config) return;
    const next = { ...config, ...change };
    void act(() => api.icalUpdate(next.calendars, next.interval_min, next.reminder));
  }

  const edit = (c: IcalCalendar, change: Partial<IcalCalendar>) =>
    save({ calendars: config!.calendars.map((x) => (x.id === c.id ? { ...x, ...change } : x)) });

  const REMINDERS: { value: GcalReminder; label: () => string }[] = [
    { value: 'off', label: () => t('remind.none') },
    { value: 'google', label: () => t('gcal.reminderGoogle') },
    ...[5, 10, 30, 60].map((n) => ({ value: { before: n }, label: () => reminderLabel(n) })),
  ];
  const same = (a: GcalReminder, b: GcalReminder) => JSON.stringify(a) === JSON.stringify(b);
</script>

<section class="card">
  <div class="section-head">
    <div class="icon"><Link size={18} /></div>
    <div>
      <h2>{t('ical.title')}</h2>
      <p class="muted small">{t('ical.body')}</p>
    </div>
  </div>

  {#if config?.calendars.length}
    <div class="row">
      <span class="grow small muted">
        {config.last_sync ? t('gcal.lastSync', { time: fmtTs(config.last_sync, { month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit' }) }) : t('gcal.never')}
      </span>
      <button class="btn small" onclick={syncIcal} disabled={ical.syncing || busy}>
        {#if ical.syncing}<span class="spin"><LoaderCircle size={15} /></span> {t('gcal.syncing')}{:else}<RefreshCw size={15} /> {t('gcal.sync')}{/if}
      </button>
    </div>

    {#each config.calendars as c (c.id)}
      <div class="cal">
        <input type="color" class="color" value={hex(c.color)} aria-label={t('ical.color')} title={t('ical.color')} disabled={busy} onchange={(e) => edit(c, { color: fromHex(e.currentTarget.value) })} />
        <input class="input name" value={c.name} aria-label={t('ical.name')} disabled={busy} onchange={(e) => edit(c, { name: e.currentTarget.value })} />
        <label class="show small muted">{t('gcal.show')} <input type="checkbox" class="switch" checked={c.visible} disabled={busy} onchange={(e) => edit(c, { visible: e.currentTarget.checked })} /></label>
        {#if removing === c.id}
          <button class="btn small danger" disabled={busy} onclick={() => { removing = null; if (replacing === c.id) replacing = null; void act(() => api.icalRemove(c.id)); }}>{t('ical.remove')}</button>
          <button class="btn small ghost" onclick={() => (removing = null)}>{t('common.cancel')}</button>
        {:else}
          <button class="btn small ghost" aria-label={t('ical.remove')} title={t('ical.remove')} disabled={busy} onclick={() => (removing = c.id)}><Trash size={15} /></button>
        {/if}
      </div>
      {#if c.error}
        <p class="note small">
          <span class="error"><TriangleAlert size={14} /> {message(c.error)}</span>
          {#if c.error === 'ical_not_found' || c.error === 'ical_missing_url'}
            <button class="link" onclick={() => (replacing = c.id)}>{t('ical.replace')}</button>
          {/if}
        </p>
      {/if}
      {#if c.unsupported}<p class="note small muted">{t('ical.unsupported', { n: c.unsupported })}</p>{/if}
    {/each}

    <div class="row">
      <span class="grow strong">{t('gcal.interval')}</span>
      <div class="segmented">
        {#each INTERVALS as n (n)}
          <button class:active={config.interval_min === n} disabled={busy} onclick={() => save({ interval_min: n })}>
            {n < 60 ? t('gcal.minutes', { n }) : t('gcal.hours', { n: n / 60 })}
          </button>
        {/each}
      </div>
    </div>

    <div class="row">
      <span class="grow">
        <span class="strong">{t('gcal.reminder')}</span><br />
        <span class="small muted">{t('gcal.reminderBody')}</span>
      </span>
      <div class="segmented wrap">
        {#each REMINDERS as r (JSON.stringify(r.value))}
          <button class:active={same(config.reminder, r.value)} disabled={busy} onclick={() => save({ reminder: r.value })}>{r.label()}</button>
        {/each}
      </div>
    </div>
  {/if}

  <div class="row add">
    <label class="field grow">
      <span>{replacing ? t('ical.urlFor', { name: replacingName ?? '' }) : t('ical.url')}</span>
      <input class="input" type="password" bind:value={url} placeholder="https://calendar.google.com/calendar/ical/…/basic.ics" autocomplete="off" spellcheck="false"
        onkeydown={(e) => e.key === 'Enter' && url.trim() && !busy && add()} />
    </label>
    {#if replacing}<button class="btn ghost" onclick={() => (replacing = null)}>{t('common.cancel')}</button>{/if}
    <button class="btn primary" onclick={add} disabled={busy || !url.trim()}>
      {#if adding}<span class="spin"><LoaderCircle size={16} /></span>{:else}<Plus size={16} />{/if} {t('ical.add')}
    </button>
  </div>
  <p class="small muted hint">
    {t('ical.hint')}
    <button class="link" onclick={() => openUrl(GOOGLE_SETTINGS)}>{t('ical.openGoogle')} <ExternalLink size={12} /></button>
  </p>
  <p class="small muted hint">{t('ical.privacy')}</p>
</section>

<style>
  .section-head {
    display: flex;
    align-items: center;
    gap: 14px;
    margin-bottom: 18px;
  }
  .icon {
    width: 40px;
    height: 40px;
    border-radius: 13px;
    display: grid;
    place-items: center;
    flex: none;
    color: var(--primary);
    background: var(--primary-soft);
  }
  .row {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 10px 14px;
    padding: 12px 0;
    border-top: 1px solid var(--border);
  }
  .add {
    align-items: flex-end;
  }
  .grow {
    flex: 1 1 200px;
    min-width: 0;
  }
  .cal {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 6px 0;
  }
  .name {
    flex: 1 1 auto;
    min-width: 0;
  }
  .color {
    width: 28px;
    height: 28px;
    padding: 0;
    border: 0;
    background: none;
    flex: none;
    cursor: pointer;
  }
  .show {
    display: inline-flex;
    align-items: center;
    gap: 8px;
    flex: none;
  }
  .note {
    margin: 0 0 8px 38px;
  }
  .hint {
    margin: 0 0 6px;
  }
  .field {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .segmented.wrap {
    flex-wrap: wrap;
  }
  .error {
    color: var(--danger);
    display: inline-flex;
    align-items: center;
    gap: 6px;
  }
  .link {
    color: var(--primary);
    display: inline-flex;
    align-items: center;
    gap: 3px;
    padding: 0;
    background: none;
    border: 0;
    cursor: pointer;
    font: inherit;
  }
  .spin {
    display: inline-flex;
    animation: spin 1s linear infinite;
  }
  @keyframes spin {
    to {
      transform: rotate(360deg);
    }
  }
</style>
