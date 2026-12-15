<script lang="ts">
  // Bottom sheet for adding or editing one event.
  import type { WebEvent } from './lib/google';
  import { t } from './lib/i18n';

  let {
    event,
    onsave,
    ondelete,
    onclose,
  }: {
    /** `id` empty for a new event. */
    event: WebEvent;
    onsave: (e: WebEvent) => Promise<void>;
    ondelete: (e: WebEvent) => Promise<void>;
    onclose: () => void;
  } = $props();

  // A copy to edit; the event itself is only replaced on save.
  function initialForm() {
    return {
      title: event.title,
      allDay: event.allDay,
      startDate: event.start.slice(0, 10),
      startTime: event.start.slice(11, 16),
      endDate: event.end.slice(0, 10),
      endTime: event.end.slice(11, 16),
      location: event.location,
      memo: event.memo,
    };
  }
  let form = $state(initialForm());
  let busy = $state(false);
  let confirming = $state(false);
  let error = $state('');

  const isNew = $derived(!event.id);
  const start = $derived(`${form.startDate}T${form.allDay ? '00:00' : form.startTime}`);
  const end = $derived(`${form.endDate}T${form.allDay ? '00:00' : form.endTime}`);
  const valid = $derived(form.allDay ? end >= start : end > start);

  // Moving the start keeps the end after it.
  function startChanged() {
    if (form.endDate < form.startDate) form.endDate = form.startDate;
    if (!form.allDay && form.endDate === form.startDate && form.endTime <= form.startTime) {
      const [h, m] = form.startTime.split(':').map(Number);
      const next = Math.min(h * 60 + m + 60, 23 * 60 + 59);
      form.endTime = `${String(Math.floor(next / 60)).padStart(2, '0')}:${String(next % 60).padStart(2, '0')}`;
    }
  }

  async function save() {
    if (!valid) {
      error = t('endBeforeStart');
      return;
    }
    busy = true;
    error = '';
    try {
      await onsave({ ...event, title: form.title.trim(), allDay: form.allDay, start, end, location: form.location, memo: form.memo });
    } catch (e) {
      error = String(e instanceof Error ? e.message : e);
      busy = false;
    }
  }

  async function remove() {
    busy = true;
    try {
      await ondelete(event);
    } catch (e) {
      error = String(e instanceof Error ? e.message : e);
      busy = false;
    }
  }
</script>

<div class="backdrop" onclick={onclose} role="presentation"></div>
<div class="sheet" role="dialog" aria-modal="true" aria-label={isNew ? t('newEvent') : t('editEvent')}>
  <div class="grip"></div>
  <header>
    <button class="link" onclick={onclose}>{t('cancel')}</button>
    <h2>{isNew ? t('newEvent') : t('editEvent')}</h2>
    <button class="link strong" onclick={save} disabled={busy}>{t('save')}</button>
  </header>

  <div class="body">
    <input bind:value={form.title} placeholder={t('title')} aria-label={t('title')} />

    <label class="toggle">
      <span>{t('allDay')}</span>
      <input type="checkbox" bind:checked={form.allDay} />
    </label>

    <div class="when">
      <span class="small muted">{t('start')}</span>
      <div class="pair">
        <input type="date" bind:value={form.startDate} onchange={startChanged} aria-label={t('start')} />
        {#if !form.allDay}<input type="time" bind:value={form.startTime} onchange={startChanged} aria-label={t('start')} />{/if}
      </div>
      <span class="small muted">{t('end')}</span>
      <div class="pair">
        <input type="date" bind:value={form.endDate} min={form.startDate} aria-label={t('end')} />
        {#if !form.allDay}<input type="time" bind:value={form.endTime} aria-label={t('end')} />{/if}
      </div>
    </div>

    <input bind:value={form.location} placeholder={t('location')} aria-label={t('location')} />
    <textarea bind:value={form.memo} rows="3" placeholder={t('memo')} aria-label={t('memo')}></textarea>

    {#if event.recurring}<p class="small muted">{t('recurringNote')}</p>{/if}
    {#if error}<p class="small error">{error}</p>{/if}

    {#if !isNew}
      {#if confirming}
        <div class="confirm">
          <span class="small">{t('deleteConfirm')}</span>
          <button class="btn" onclick={() => (confirming = false)}>{t('cancel')}</button>
          <button class="btn danger" onclick={remove} disabled={busy}>{t('delete')}</button>
        </div>
      {:else}
        <button class="btn danger wide" onclick={() => (confirming = true)}>{t('delete')}</button>
      {/if}
    {/if}
  </div>
</div>

<style>
  .backdrop {
    position: fixed;
    inset: 0;
    background: rgba(23, 26, 40, 0.4);
    z-index: 20;
  }
  .sheet {
    position: fixed;
    left: 0;
    right: 0;
    bottom: 0;
    z-index: 21;
    max-height: 92dvh;
    overflow-y: auto;
    background: var(--bg);
    border-radius: 20px 20px 0 0;
    padding: 8px 16px calc(24px + env(safe-area-inset-bottom));
    animation: up 0.22s ease-out;
  }
  @keyframes up {
    from {
      transform: translateY(40px);
      opacity: 0;
    }
  }
  @media (prefers-reduced-motion: reduce) {
    .sheet {
      animation: none;
    }
  }
  .grip {
    width: 40px;
    height: 5px;
    border-radius: 3px;
    background: var(--border);
    margin: 0 auto 8px;
  }
  header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    min-height: 44px;
  }
  h2 {
    font-size: 17px;
    margin: 0;
  }
  .link {
    color: var(--primary);
    min-height: 44px;
    padding: 0 4px;
  }
  .strong {
    font-weight: 700;
  }
  .body {
    display: grid;
    gap: 12px;
    padding-top: 8px;
  }
  .toggle {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 12px 14px;
    border-radius: 12px;
    background: var(--surface);
    border: 1px solid var(--border);
  }
  .toggle input {
    width: 22px;
    height: 22px;
    accent-color: var(--primary);
  }
  .when {
    display: grid;
    gap: 6px;
  }
  .pair {
    display: grid;
    grid-template-columns: 1fr auto;
    gap: 8px;
  }
  .pair input[type='time'] {
    width: 120px;
  }
  .error {
    color: var(--danger);
    margin: 0;
  }
  .wide {
    width: 100%;
  }
  .confirm {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
  }
  .confirm span {
    flex: 1 1 100%;
  }
  .confirm .btn {
    flex: 1;
  }
</style>
